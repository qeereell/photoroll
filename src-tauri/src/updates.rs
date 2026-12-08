use crate::{
    update_install::{self as install, Installation},
    update_package as package,
};
use chrono::DateTime;
use reqwest::{header, redirect, Client, StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Write};
use std::{cmp::Ordering, time::Duration};
use tauri::AppHandle;
use tauri::{ipc::Channel, Manager, State};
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
    AssetUnavailable,
    InvalidPackage,
    Disk,
    Busy,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    published_at: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    state: String,
    digest: Option<String>,
}

struct Source {
    latest: String,
    download: String,
    fixture: bool,
}

impl Source {
    fn current() -> Self {
        #[cfg(feature = "update-test-source")]
        if std::env::args_os().any(|arg| arg == "--background-check") {
            if let Some(port) = std::env::var("PHOTO_ROLL_UPDATE_TEST_PORT")
                .ok()
                .and_then(|value| value.parse::<u16>().ok())
            {
                return Self {
                    latest: format!("http://127.0.0.1:{port}/latest"),
                    download: format!("http://127.0.0.1:{port}/download/"),
                    fixture: true,
                };
            }
        }
        Self {
            latest: LATEST_URL.to_owned(),
            download: "https://github.com/qeereell/photoroll/releases/download/".to_owned(),
            fixture: false,
        }
    }

    fn asset<'a>(&self, release: &'a GitHubRelease) -> Option<&'a Asset> {
        let version = release_version(&release.tag_name)?;
        // The publishable update format uses plain stable version numbers.
        if release.tag_name != format!("v{version}") || !version.build.is_empty() {
            return None;
        }
        let name = format!("Photo-Roll-{version}-windows-x64.zip");
        let suffix = format!("{}/{name}", release.tag_name);
        let expected = format!("https://github.com/qeereell/photoroll/releases/download/{suffix}");
        let mut matches = release.assets.iter().filter(|asset| asset.name == name);
        let asset = matches.next()?;
        (matches.next().is_none()
            && asset.browser_download_url == expected
            && asset.state == "uploaded"
            && (1..=package::MAX_ARCHIVE).contains(&asset.size)
            && asset
                .digest
                .as_deref()
                .and_then(|value| value.strip_prefix("sha256:"))
                .is_some_and(package::digest))
        .then_some(asset)
    }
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
        installable: bool,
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

fn describe(
    release: &GitHubRelease,
    installed: &Version,
    installable: bool,
) -> Result<UpdateCheck, UpdateError> {
    let invalid = UpdateError::InvalidResponse;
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
        tag: release.tag_name.clone(),
        publication_date,
        notes: release.body.clone().unwrap_or_default(),
        installable,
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

async fn latest(source: &Source) -> Result<Option<GitHubRelease>, UpdateError> {
    let client = Client::builder()
        .https_only(!source.fixture)
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .user_agent("Photo-Roll")
        .build()
        .map_err(|_| UpdateError::Network)?;
    let mut response = client
        .get(&source.latest)
        .header(header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|_| UpdateError::Network)?;
    let status = response.status();
    if !has_response_body(status, response.headers())? {
        return Ok(None);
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
    serde_json::from_slice(&reply)
        .map(Some)
        .map_err(|_| UpdateError::InvalidResponse)
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    installation: State<'_, Installation>,
) -> Result<UpdateCheck, UpdateError> {
    let source = Source::current();
    match latest(&source).await? {
        Some(release) => describe(
            &release,
            &app.package_info().version,
            install::supported(&installation.exe) && source.asset(&release).is_some(),
        ),
        None => Ok(UpdateCheck::NoReleases),
    }
}

#[derive(Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Progress {
    Checking,
    Downloading { received: u64, total: u64 },
    Verifying,
    Preparing,
    Restarting,
}

async fn download(
    source: &Source,
    tag: &str,
    asset: &Asset,
    path: &std::path::Path,
    progress: &Channel<Progress>,
) -> Result<(), UpdateError> {
    let client = Client::builder()
        .https_only(!source.fixture)
        .redirect(redirect::Policy::custom(|redirect| {
            let url = redirect.url();
            if redirect.previous().len() <= 3
                && url.scheme() == "https"
                && url.host_str() == Some("release-assets.githubusercontent.com")
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
            {
                redirect.follow()
            } else {
                redirect.error("Unexpected GitHub download redirect")
            }
        }))
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(1800))
        .user_agent("Photo-Roll")
        .build()
        .map_err(|_| UpdateError::Network)?;
    let mut response = client
        .get(format!("{}{tag}/{}", source.download, asset.name))
        .send()
        .await
        .map_err(|_| UpdateError::Network)?;
    if response.status() != StatusCode::OK {
        return Err(UpdateError::Network);
    }
    if response
        .content_length()
        .is_some_and(|size| size != asset.size)
    {
        return Err(UpdateError::InvalidPackage);
    }

    let mut file = BufWriter::new(std::fs::File::create(path).map_err(|_| UpdateError::Disk)?);
    let mut sha = Sha256::new();
    let mut received = 0u64;
    let mut last = std::time::Instant::now();
    let _ = progress.send(Progress::Downloading {
        received,
        total: asset.size,
    });
    while let Some(chunk) = response.chunk().await.map_err(|_| UpdateError::Network)? {
        received += chunk.len() as u64;
        if received > asset.size {
            return Err(UpdateError::InvalidPackage);
        }
        file.write_all(&chunk).map_err(|_| UpdateError::Disk)?;
        sha.update(&chunk);
        if last.elapsed() >= Duration::from_millis(200) || received == asset.size {
            let _ = progress.send(Progress::Downloading {
                received,
                total: asset.size,
            });
            last = std::time::Instant::now();
        }
    }
    let digest = format!("sha256:{:x}", sha.finalize());
    if received != asset.size || Some(digest.as_str()) != asset.digest.as_deref() {
        return Err(UpdateError::InvalidPackage);
    }
    file.flush().map_err(|_| UpdateError::Disk)
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    tag: String,
    progress: Channel<Progress>,
) -> Result<(), UpdateError> {
    let installation = app.state::<Installation>();
    let _busy = installation
        .busy
        .try_lock()
        .map_err(|_| UpdateError::Busy)?;
    if !install::supported(&installation.exe) {
        return Err(UpdateError::AssetUnavailable);
    }
    let _ = progress.send(Progress::Checking);
    let source = Source::current();
    let installed = app.package_info().version.clone();
    let release = latest(&source)
        .await?
        .ok_or(UpdateError::AssetUnavailable)?;
    if !matches!(describe(&release, &installed, true)?,
        UpdateCheck::Release { comparison: ReleaseComparison::UpdateAvailable, tag: latest_tag, .. } if latest_tag == tag)
    {
        return Err(UpdateError::AssetUnavailable);
    }
    let asset = source
        .asset(&release)
        .ok_or(UpdateError::AssetUnavailable)?;
    let preparation = install::prepare(&installation.root).map_err(|_| UpdateError::Disk)?;
    let archive = preparation.stage.join("kit/package.zip");
    let extracted = preparation.stage.join("kit/new");
    download(&source, &tag, asset, &archive, &progress).await?;
    let _ = progress.send(Progress::Verifying);
    let version = tag[1..].to_owned();
    let background = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let paths = package::unpack(&archive, &extracted, &version).map_err(|error| match error
            .kind()
        {
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::StorageFull => {
                UpdateError::Disk
            }
            _ => UpdateError::InvalidPackage,
        })?;
        let _ = std::fs::remove_file(archive);
        let _ = progress.send(Progress::Preparing);
        install::handoff(
            &background.state::<Installation>(),
            preparation,
            paths,
            version,
        )
        .map_err(|_| UpdateError::Disk)?;
        let _ = progress.send(Progress::Restarting);
        Ok(())
    })
    .await
    .map_err(|_| UpdateError::Disk)??;
    drop(_busy);
    // Allow WebView2 to paint the restart state before normal Tauri shutdown.
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(350));
        app.exit(0);
    });
    Ok(())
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
            "body": "РџРµСЂРІС‹Рµ СЃС‚СЂРѕРєРё\n- РџСѓРЅРєС‚\n\n<script>С‚РµРєСЃС‚</script>\nРџРѕСЃР»РµРґРЅСЏСЏ СЃС‚СЂРѕРєР°",
            "draft": false,
            "prerelease": false
        })
    }

    fn parse(value: Value) -> Result<UpdateCheck, UpdateError> {
        let release = serde_json::from_value(value).map_err(|_| UpdateError::InvalidResponse)?;
        describe(&release, &Version::new(0, 1, 1), false)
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
                ..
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

    #[test]
    fn only_accepts_the_uploaded_zip_for_the_exact_stable_tag() {
        let source = Source::current();
        let name = "Photo-Roll-0.1.2-windows-x64.zip";
        let url = format!("https://github.com/qeereell/photoroll/releases/download/v0.1.2/{name}");
        let asset = json!({
            "name": name, "browser_download_url": url, "size": 42, "state": "uploaded",
            "digest": format!("sha256:{}", "a".repeat(64)),
        });
        let mut fixture = release("v0.1.2");
        fixture["assets"] = json!([asset.clone()]);
        let parsed = |value| serde_json::from_value::<GitHubRelease>(value).unwrap();
        assert!(source.asset(&parsed(fixture.clone())).is_some());

        for (key, value) in [
            ("digest", Value::Null),
            ("state", json!("new")),
            ("size", json!(package::MAX_ARCHIVE + 1)),
            ("browser_download_url", json!(url.replace("v0.1.2", "v0.1.3"))),
            ("browser_download_url", json!(url.replace("qeereell", "unrelated"))),
        ] {
            let mut invalid = fixture.clone();
            invalid["assets"][0][key] = value;
            assert!(source.asset(&parsed(invalid)).is_none());
        }
        fixture["assets"] = json!([asset.clone(), asset]);
        assert!(source.asset(&parsed(fixture)).is_none());
    }
}
