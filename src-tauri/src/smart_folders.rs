use super::{error, AppState};
use photobase_core::smart_folders::{self, Change, Resolved};
use tauri::State;

#[tauri::command]
pub async fn smart_folder_list(state: State<'_, AppState>) -> Result<Vec<Resolved>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || smart_folders::list(&database).map_err(error))
        .await
        .map_err(error)?
}

#[tauri::command]
pub async fn smart_folder_change(
    state: State<'_, AppState>,
    change: Change,
) -> Result<Option<Resolved>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        smart_folders::change(&database, change).map_err(error)
    })
    .await
    .map_err(error)?
}
