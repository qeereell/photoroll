use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Serialize;
use tauri::AppHandle;
use windows::{core::PCWSTR, Win32::UI::Shell::ShellExecuteW};

// Public destinations approved for inclusion in Photo Roll.
const EMAIL: &str = "qeereell@gmail.com";
const TELEGRAM_USERNAME: &str = "qeereell";
const SUBJECT: &str = "Photo Roll — сообщение об ошибке";

#[derive(Serialize)]
pub struct SupportDraft {
    email: &'static str,
    body: String,
    telegram_username: &'static str,
}

fn draft(version: &str) -> SupportDraft {
    SupportDraft {
        email: EMAIL,
        body: format!(
            "Что произошло?\r\n\r\nКак повторить ошибку?\r\n\r\nВерсия Photo Roll: {version}"
        ),
        telegram_username: TELEGRAM_USERNAME,
    }
}

fn mailto(draft: &SupportDraft) -> String {
    let subject = utf8_percent_encode(SUBJECT, NON_ALPHANUMERIC);
    let body = utf8_percent_encode(&draft.body, NON_ALPHANUMERIC);
    format!("mailto:{}?subject={subject}&body={body}", draft.email)
}

pub(crate) fn open_destination(destination: &str) -> Result<(), ()> {
    let wide: Vec<u16> = destination.encode_utf16().chain([0]).collect();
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

#[tauri::command]
pub fn support_draft(app: AppHandle) -> SupportDraft {
    draft(&app.package_info().version.to_string())
}

#[tauri::command]
pub fn open_support_email(app: AppHandle) -> Result<(), ()> {
    open_destination(&mailto(&support_draft(app)))
}

#[tauri::command]
pub fn open_support_telegram() -> Result<(), ()> {
    open_destination(&format!("https://t.me/{TELEGRAM_USERNAME}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use percent_encoding::percent_decode_str;

    #[test]
    fn mailto_contains_only_the_public_recipient_subject_and_template() {
        let draft = draft("0.0.0-test");
        let url = mailto(&draft);
        let (recipient, query) = url.split_once('?').unwrap();
        assert_eq!(recipient, "mailto:qeereell@gmail.com");
        let fields: Vec<_> = query.split('&').collect();
        assert_eq!(fields.len(), 2);
        let subject = fields[0].strip_prefix("subject=").unwrap();
        let body = fields[1].strip_prefix("body=").unwrap();
        assert_eq!(percent_decode_str(subject).decode_utf8().unwrap(), SUBJECT);
        assert_eq!(
            percent_decode_str(body).decode_utf8().unwrap(),
            "Что произошло?\r\n\r\nКак повторить ошибку?\r\n\r\nВерсия Photo Roll: 0.0.0-test"
        );
        assert!(!query.contains(['\r', '\n', '+', ' ']));
        assert_eq!(draft.telegram_username, "qeereell");
    }
}
