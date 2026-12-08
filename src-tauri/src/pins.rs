use super::AppState;
use photobase_core::pins::{self, Change, Kind, Pin};
use tauri::State;

#[tauri::command]
pub async fn pin_list(state: State<'_, AppState>) -> Result<Vec<Pin>, String> {
    let catalog = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut items = pins::list(&catalog, Kind::Person).map_err(super::error)?;
        items.extend(pins::list(&catalog, Kind::Event).map_err(super::error)?);
        Ok(items)
    })
    .await
    .map_err(super::error)?
}

#[tauri::command]
pub async fn pin_change(
    state: State<'_, AppState>,
    kind: Kind,
    change: Change,
) -> Result<(), String> {
    let catalog = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pins::change(&catalog, kind, change).map_err(super::error)
    })
    .await
    .map_err(super::error)?
}

#[tauri::command]
pub async fn pin_open(
    state: State<'_, AppState>,
    kind: Kind,
    token: String,
) -> Result<serde_json::Value, String> {
    let catalog = state.database.clone();
    let faces = state.identities.clone();
    tauri::async_runtime::spawn_blocking(move || match kind {
        Kind::Event => photobase_core::events::pinned(&catalog, &token)
            .map_err(super::error)
            .and_then(|e| serde_json::to_value(e).map_err(super::error)),
        Kind::Person => photobase_faces::people::PeopleStore::open(&faces, &catalog)
            .and_then(|s| s.pinned(&token))
            .map_err(super::error)
            .and_then(|p| serde_json::to_value(p).map_err(super::error)),
    })
    .await
    .map_err(super::error)?
}
