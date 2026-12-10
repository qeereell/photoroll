use super::{error, LibraryState};
use photobase_core::smart_folders::{self, Change, Resolved};

#[tauri::command]
pub async fn smart_folder_list(state: LibraryState<'_>) -> Result<Vec<Resolved>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || smart_folders::list(&database).map_err(error))
        .await
        .map_err(error)?
}

#[tauri::command]
pub async fn smart_folder_change(
    state: LibraryState<'_>,
    change: Change,
) -> Result<Option<Resolved>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        smart_folders::change(&database, change).map_err(error)
    })
    .await
    .map_err(error)?
}
