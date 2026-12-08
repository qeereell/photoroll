use chrono::DateTime;
use reqwest::{header, redirect, Client, StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, time::Duration};
use tauri::AppHandle;
use windows::{core::PCWSTR, Win32::UI::Shell::ShellExecuteW};

const LATEST_URL: &str = "https://api.github.com/repos/qeereell/photoroll/releases/latest";
const RELEASE_PAGE: &str = "https://github.com/qeereell/photoroll/releases/tag/";
const MAX_REPLY_SIZE: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateError {
    Network,
    RateLimited,
    InvalidResponse,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    published_at: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseComparison {
    UpdateAvailable,
    UpToDate,
    InstalledNewer,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpdateCheck {
    NoReleases,
    Release {
        comparison: ReleaseComparison,
        tag: String,
        publication_date: String,
        notes: String,
    },
}

fn release_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    version.pre.is_empty().then_some(version)
}

fn release_page(tag: &str) -> Option<String> {
    release_version(tag)?;
    Some(format!("{RELEASE_PAGE}{}", tag.replace('+', "%2B")))
}

fn parse_release(reply: &[u8], installed: &Version) -> Result<UpdateCheck, UpdateError> {
    let invalid = UpdateError::InvalidResponse;
    let release: GitHubRelease = serde_json::from_slice(reply).map_err(|_| invalid)?;
    if release.draft || release.prerelease {
        return Err(invalid);
    }

    let version = release_version(&release.tag_name).ok_or(invalid)?;
    let page = release_page(&release.tag_name).ok_or(invalid)?;
    if release.html_url != page && release.html_url != format!("{RELEASE_PAGE}{}", release.tag_name)
    {
        return Err(invalid);
    }
    let publication_date = DateTime::parse_from_rfc3339(&release.published_at)
        .map_err(|_| invalid)?
        .to_utc()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    let comparison = match version.cmp_precedence(installed) {
        Ordering::Greater => ReleaseComparison::UpdateAvailable,
        Ordering::Equal => ReleaseComparison::UpToDate,
        Ordering::Less => ReleaseComparison::InstalledNewer,
    };

    Ok(UpdateCheck::Release {
        comparison,
        tag: release.tag_name,
        publication_date,
        notes: release.body.unwrap_or_default(),
    })
}

fn has_response_body(status: StatusCode, headers: &header::HeaderMap) -> Result<bool, UpdateError> {
    match status {
        StatusCode::OK => Ok(true),
        StatusCode::NOT_FOUND => Ok(false),
        StatusCode::TOO_MANY_REQUESTS => Err(UpdateError::RateLimited),
        StatusCode::FORBIDDEN
            if headers.contains_key(header::RETRY_AFTER)
                || headers
                    .get("x-ratelimit-remaining")
                    .is_some_and(|value| value == "0") =>
        {
            Err(UpdateError::RateLimited)
        }
        StatusCode::FORBIDDEN => Ok(true),
        status if status.is_server_error() => Err(UpdateError::Network),
        _ => Err(UpdateError::InvalidResponse),
    }
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<UpdateCheck, UpdateError> {
    let client = Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .user_agent("Photo-Roll")
        .build()
        .map_err(|_| UpdateError::Network)?;
    let mut response = client
        .get(LATEST_URL)
        .header(header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|_| UpdateError::Network)?;
    let status = response.status();
    if !has_response_body(status, response.headers())? {
        return Ok(UpdateCheck::NoReleases);
    }
    if response
        .content_length()
        .is_some_and(|bytes| bytes > MAX_REPLY_SIZE as u64)
    {
        return Err(UpdateError::InvalidResponse);
    }
    let mut reply = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UpdateError::Network)? {
        if chunk.len() > MAX_REPLY_SIZE - reply.len() {
            return Err(UpdateError::InvalidResponse);
        }
        reply.extend_from_slice(&chunk);
    }
    // GitHub may omit Retry-After on secondary rate limits.
    if status == StatusCode::FORBIDDEN {
        let body: serde_json::Value =
            serde_json::from_slice(&reply).map_err(|_| UpdateError::InvalidResponse)?;
        return Err(
            if body["message"]
                .as_str()
                .is_some_and(|message| message.to_ascii_lowercase().contains("rate limit"))
            {
                UpdateError::RateLimited
            } else {
                UpdateError::InvalidResponse
            },
        );
    }
    parse_release(&reply, &app.package_info().version)
}

#[tauri::command]
pub fn open_release_page(tag: String) -> Result<(), ()> {
    let url = release_page(&tag).ok_or(())?;
    let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn release(tag: &str) -> Value {
        json!({
            "tag_name": tag,
            "html_url": format!("{RELEASE_PAGE}{tag}"),
            "published_at": "2026-12-09T01:00:00+03:00",
            "body": "Первые строки\n- Пункт\n\n<script>текст</script>\nПоследняя строка",
            "draft": false,
            "prerelease": false
        })
    }

    fn parse(value: Value) -> Result<UpdateCheck, UpdateError> {
        parse_release(&serde_json::to_vec(&value).unwrap(), &Version::new(0, 1, 1))
    }

    #[test]
    fn compares_semver_and_preserves_every_line() {
        for (tag, expected) in [
            ("v0.1.10", ReleaseComparison::UpdateAvailable),
            ("v0.1.1+build.2", ReleaseComparison::UpToDate),
            ("0.1.0", ReleaseComparison::InstalledNewer),
        ] {
            let fixture = release(tag);
            let UpdateCheck::Release {
                comparison,
                tag: actual_tag,
                publication_date,
                notes,
            } = parse(fixture.clone()).unwrap()
            else {
                panic!("release expected")
            };
            assert_eq!(comparison, expected);
            assert_eq!(actual_tag, tag);
            assert_eq!(publication_date, "2026-12-08");
            assert_eq!(notes, fixture["body"].as_str().unwrap());
        }
    }

    #[test]
    fn rejects_non_stable_or_malformed_releases() {
        for tag in [
            "v0.1.2-rc.1",
            "v0.1",
            "v00.1.2",
            "https://example.com",
            "../tag",
        ] {
            assert_eq!(
                parse(release(tag)).unwrap_err(),
                UpdateError::InvalidResponse
            );
            assert_eq!(release_page(tag), None);
        }
        for (key, value) in [
            ("draft", json!(true)),
            ("prerelease", json!(true)),
            ("published_at", Value::Null),
            ("published_at", json!("2026-02-31T14:00:00Z")),
            ("body", json!({"html": "<p>text</p>"})),
            ("html_url", json!("https://example.com/v0.1.2")),
            ("html_url", json!("https://github.com/qeereell/photoroll/releases/tag/v0.1.3")),
            ("html_url", json!("https://github.com/qeereell/photoroll/releases/tag/v0.1.2?redirect=https://example.com")),
        ] {
            let mut fixture = release("v0.1.2");
            fixture[key] = value;
            assert_eq!(parse(fixture).unwrap_err(), UpdateError::InvalidResponse);
        }
        assert_eq!(
            release_page("v0.1.1+build.2").unwrap(),
            "https://github.com/qeereell/photoroll/releases/tag/v0.1.1%2Bbuild.2"
        );
    }

    #[test]
    fn classifies_github_statuses() {
        let mut headers = header::HeaderMap::new();
        assert_eq!(
            has_response_body(StatusCode::NOT_FOUND, &headers),
            Ok(false)
        );
        assert_eq!(has_response_body(StatusCode::OK, &headers), Ok(true));
        assert_eq!(has_response_body(StatusCode::FORBIDDEN, &headers), Ok(true));
        assert_eq!(
            has_response_body(StatusCode::TOO_MANY_REQUESTS, &headers),
            Err(UpdateError::RateLimited)
        );
        assert_eq!(
            has_response_body(StatusCode::BAD_GATEWAY, &headers),
            Err(UpdateError::Network)
        );
        assert_eq!(
            has_response_body(StatusCode::FOUND, &headers),
            Err(UpdateError::InvalidResponse)
        );
        headers.insert(
            "x-ratelimit-remaining",
            header::HeaderValue::from_static("0"),
        );
        assert_eq!(
            has_response_body(StatusCode::FORBIDDEN, &headers),
            Err(UpdateError::RateLimited)
        );
    }
}
