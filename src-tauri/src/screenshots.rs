use crate::AppState;
use photobase_core::screenshots::{self, ScreenshotPage};
use serde::Serialize;
use std::path::Path;
use tauri::State;

#[tauri::command]
pub async fn screenshot_count(state: State<'_, AppState>) -> Result<u64, String> {
    let database = state.database.clone();
    // Classification can wait for the scanner's SQLite writer. Keep that
    // wait off the window thread so the gallery can read committed revisions.
    tauri::async_runtime::spawn_blocking(move || {
        screenshots::screenshot_count(&database).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn screenshot_list(
    state: State<'_, AppState>,
    category: Option<String>,
    offset: u64,
    limit: u32,
) -> Result<ScreenshotPage, String> {
    screenshots::list_screenshots(&state.database, category.as_deref(), offset, limit)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn screenshot_action(
    state: State<'_, AppState>,
    photo_id: i64,
    action: String,
) -> Result<(), String> {
    screenshots::set_screenshot_action(&state.database, photo_id, &action)
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct TrashResult {
    pub deleted_ids: Vec<i64>,
    pub failed_ids: Vec<i64>,
    pub errors: Vec<String>,
}

#[cfg(windows)]
fn move_to_trash(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FO_DELETE, SHFILEOPSTRUCTW,
    };

    // SHFileOperation requires double null-terminated wide string
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: Default::default(),
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(wide.as_ptr()),
        pTo: windows::core::PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        fAnyOperationsAborted: Default::default(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: windows::core::PCWSTR::null(),
    };

    let ret = unsafe { SHFileOperationW(&mut op) };
    if ret != 0 {
        return Err(format!("Не удалось переместить файл в корзину (код ошибки: {ret})"));
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_to_trash(_path: &Path) -> Result<(), String> {
    Err("Безопасное перемещение в корзину поддерживается только в Windows".to_string())
}

#[tauri::command]
pub fn screenshot_batch_trash(
    state: State<'_, AppState>,
    photo_ids: Vec<i64>,
) -> Result<TrashResult, String> {
    let connection = rusqlite::Connection::open(&state.database).map_err(|e| e.to_string())?;
    let mut deleted_ids = Vec::new();
    let mut failed_ids = Vec::new();
    let mut errors = Vec::new();

    for id in photo_ids {
        let path_str: Option<String> = connection
            .query_row("SELECT path FROM photos WHERE id=?1", [id], |row| row.get(0))
            .ok();

        let Some(p) = path_str else {
            failed_ids.push(id);
            errors.push(format!("Фото #{id} не найдено в базе"));
            continue;
        };

        let file_path = Path::new(&p);
        if !file_path.exists() {
            // Already absent from disk, clean up from database
            let _ = connection.execute("DELETE FROM photos WHERE id=?1", [id]);
            deleted_ids.push(id);
            continue;
        }

        match move_to_trash(file_path) {
            Ok(()) => {
                // Delete from database (foreign keys and cascade will clean up details/screenshots/roots)
                let _ = connection.execute("DELETE FROM photos WHERE id=?1", [id]);
                deleted_ids.push(id);
            }
            Err(e) => {
                failed_ids.push(id);
                errors.push(format!("{p}: {e}"));
            }
        }
    }

    Ok(TrashResult {
        deleted_ids,
        failed_ids,
        errors,
    })
}
