use super::LibraryState;
use photobase_core::albums;

#[tauri::command]
pub async fn album_list(state: LibraryState<'_>) -> Result<Vec<albums::Album>, String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || albums::list(&db).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn album_change(
    state: LibraryState<'_>,
    action: String,
    id: Option<i64>,
    name: Option<String>,
    ids: Option<Vec<i64>>,
) -> Result<i64, String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        albums::change(&db, &action, id, name, &ids.unwrap_or_default()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
