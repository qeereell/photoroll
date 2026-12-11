#![cfg_attr(
    all(not(debug_assertions), not(feature = "media-profile")),
    windows_subsystem = "windows"
)]

mod appearance;
mod scan_job;
mod objects;
mod screenshots;
mod smart_folders;
mod storage;
mod video_shell;
mod videos;
mod video_native;
mod albums;
mod events;
mod pins;
mod places;
mod offline_archive;
mod offline_maps;
mod duplicates;
mod updates;
mod support;
mod update_install;
mod update_package;
#[cfg(windows)]
mod duplicate_recycle;

use photobase_core::catalog::{self, GalleryQuery, PhotoItem, PhotoPage, PhotoRoot};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tauri::ipc::{CommandArg, CommandItem, InvokeError};
use tauri::{Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

struct AppState {
    database: PathBuf,
    catalog_session: Arc<Mutex<Option<rusqlite::Connection>>>,
    library_access: Arc<tokio::sync::RwLock<()>>,
    library_needs_recovery: Arc<AtomicBool>,
    default_data_directory: PathBuf,
    cache: PathBuf,
    identities: PathBuf,
    scan: Arc<scan_job::Job>,
    thumbnail_permits: u32,
    viewer_permits: u32,
    thumbnails_media: Arc<tokio::sync::Semaphore>,
    viewer_media: Arc<tokio::sync::Semaphore>,
    faces_media: Arc<tokio::sync::Semaphore>,
    faces: Arc<photobase_faces::queue::Queue>,
    foreground: Arc<AtomicUsize>,
    video_media: Arc<tokio::sync::Semaphore>,
}

// Keep catalog commands (including in-flight writes and asset generation) outside
// the interval in which the reset swaps database files.
struct LibraryState<'a> {
    state: State<'a, AppState>,
    _access: tokio::sync::OwnedRwLockReadGuard<()>,
}

impl std::ops::Deref for LibraryState<'_> {
    type Target = AppState;

    fn deref(&self) -> &AppState {
        &self.state
    }
}

impl<'a, R: tauri::Runtime> CommandArg<'a, R> for LibraryState<'a> {
    fn from_command(command: CommandItem<'a, R>) -> Result<Self, InvokeError> {
        let state = State::<AppState>::from_command(command)?;
        let access = state.library_access.clone().try_read_owned().map_err(|_| {
            InvokeError::from("Выполняется сброс каталога. Повторите действие чуть позже.")
        })?;
        if state.library_needs_recovery.load(Ordering::Acquire) {
            return Err(InvokeError::from("Перезапустите Photo Roll, чтобы восстановить каталог."));
        }
        Ok(Self {
            state,
            _access: access,
        })
    }
}

struct Foreground(Arc<AtomicUsize>);
impl Foreground {
    fn new(value: &Arc<AtomicUsize>) -> Self {
        value.fetch_add(1, Ordering::AcqRel);
        Self(value.clone())
    }
}
impl Drop for Foreground {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Serialize)]
struct FaceState {
    assets: photobase_faces::queue::Assets,
    progress: photobase_faces::queue::Status,
}
#[tauri::command]
fn face_status(state: State<'_, AppState>) -> FaceState {
    FaceState {
        assets: state.faces.assets(),
        progress: state.faces.status(),
    }
}
#[tauri::command]
fn start_faces(state: LibraryState<'_>) -> Result<photobase_faces::queue::Status, String> {
    state.scan.start_legacy_faces(&state.faces).map_err(error)
}
#[tauri::command]
fn control_faces(
    state: LibraryState<'_>,
    action: String,
) -> Result<photobase_faces::queue::Status, String> {
    state.faces.control(&action).map_err(error)
}

#[derive(Serialize)]
struct Startup {
    roots: Vec<PhotoRoot>,
    theme: String,
    guide: String,
    accent: Option<String>,
    group_similar: bool,
    hide_screenshots: bool,
    data_directory: PathBuf,
    default_data_directory: PathBuf,
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(serde::Deserialize)]
#[serde(default)]
struct PeopleQuery {
    mode: String,
    offset: u64,
    limit: u32,
    search: String,
    person_id: Option<i64>,
    photo_id: Option<i64>,
    face_id: Option<i64>,
    face_ids: Vec<i64>,
    after: i64,
    include_weak: bool,
    threshold: Option<f32>,
}
impl Default for PeopleQuery {
    fn default() -> Self {
        Self {
            mode: String::new(),
            offset: 0,
            limit: 48,
            search: String::new(),
            person_id: None,
            photo_id: None,
            face_id: None,
            face_ids: Vec::new(),
            after: 0,
            include_weak: false,
            threshold: None,
        }
    }
}
#[tauri::command]
async fn people_query(
    state: LibraryState<'_>,
    query: PeopleQuery,
) -> Result<serde_json::Value, String> {
    let identities = state.identities.clone();
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store =
            photobase_faces::people::PeopleStore::open(&identities, &database).map_err(error)?;
        match query.mode.as_str() {
            "person_record" => serde_json::to_value(
                store
                    .person(query.person_id.ok_or("Р’С‹Р±РµСЂРёС‚Рµ С‡РµР»РѕРІРµРєР°")?)
                    .map_err(error)?,
            ),
            "summary" => serde_json::to_value(store.summary().map_err(error)?),
            "people" => serde_json::to_value(
                store
                    .people(query.offset, query.limit, &query.search)
                    .map_err(error)?,
            ),
            "suggestions" => serde_json::to_value(
                store
                    .suggestions_with_options(
                        query.person_id.ok_or("Р’С‹Р±РµСЂРёС‚Рµ С‡РµР»РѕРІРµРєР°")?,
                        query.after,
                        query.include_weak,
                    )
                    .map_err(error)?,
            ),
            "suggestion_mosaic" => serde_json::to_value(
                store.suggestion_mosaic(query.person_id.ok_or("Выберите человека")?).map_err(error)?,
            ),
            "profile_suggestion" => serde_json::to_value(
                store.profile_suggestion(query.person_id.ok_or("Выберите человека")?).map_err(error)?,
            ),
            "assignable_faces" => serde_json::to_value(
                store.assignable_faces(query.person_id.ok_or("Выберите человека")?, &query.face_ids).map_err(error)?,
            ),
            "clusters" => serde_json::to_value(
                store
                    .clusters(query.threshold.unwrap_or(photobase_faces::people::DEFAULT_GROUP_THRESHOLD))
                    .map_err(error)?,
            ),
            "cluster_overview" => serde_json::to_value(store.cluster_overview().map_err(error)?),
            "photo_match" => serde_json::to_value(
                store.photo_match(query.face_id.ok_or("Выберите лицо")?).map_err(error)?,
            ),
            "latest_batch" => serde_json::to_value(store.latest_batch().map_err(error)?),
            _ => serde_json::to_value(
                store
                    .faces(&photobase_faces::people::FaceQuery {
                        mode: query.mode,
                        offset: query.offset,
                        limit: query.limit,
                        person_id: query.person_id,
                        photo_id: query.photo_id,
                    })
                    .map_err(error)?,
            ),
        }
        .map_err(error)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
async fn people_change(
    app: tauri::AppHandle,
    state: LibraryState<'_>,
    change: photobase_faces::people::Change,
) -> Result<Option<i64>, String> {
    let identities = state.identities.clone();
    let database = state.database.clone();
    let (id, refresh) = tauri::async_runtime::spawn_blocking(move || {
        photobase_faces::people::PeopleStore::open(&identities, &database)
            .and_then(|mut store| store.change_with_refresh(change))
            .map_err(error)
    })
    .await
    .map_err(error)??;
    if let Some(refresh) = refresh {
        let _ = app.emit("people-suggestion-refreshed", refresh);
    }
    Ok(id)
}
#[tauri::command]
async fn face_image(
    app: tauri::AppHandle,
    state: LibraryState<'_>,
    face_id: i64,
    crop: Option<[f32; 4]>,
    person_id: Option<i64>,
) -> Result<String, String> {
    let foreground = Foreground::new(&state.foreground);
    let permit = Arc::clone(&state.faces_media)
        .acquire_owned()
        .await
        .map_err(error)?;
    let identities = state.identities.clone();
    let database = state.database.clone();
    let cache = state.cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _foreground = foreground;
        let _permit = permit;
        let mut store =
            photobase_faces::people::PeopleStore::open(&identities, &database).map_err(error)?;
        let path = photobase_faces::people::render_face(&store, &database, &cache, face_id, crop)
            .map_err(error)?;
        if let Some(person) = person_id {
            let face = store.face(face_id).map_err(error)?;
            store
                .portrait(
                    person,
                    face_id,
                    crop.unwrap_or_else(|| photobase_faces::people::default_crop(&face)),
                    &path,
                )
                .map_err(error)?;
        }
        app.asset_protocol_scope()
            .allow_file(&path)
            .map_err(error)?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn startup(state: LibraryState<'_>) -> Result<Startup, String> {
    let database = state.database.clone();
    let default_data_directory = state.default_data_directory.clone();
    tauri::async_runtime::spawn_blocking(move || {
        Ok(Startup {
            data_directory: database.parent().unwrap().to_path_buf(),
            default_data_directory,
            group_similar: catalog::setting(&database, "group_similar")
                .map_err(error)?
                .as_deref()
                != Some("false"),
            hide_screenshots: catalog::setting(&database, "hide_screenshots")
                .map_err(error)?
                .as_deref()
                == Some("true"),
            accent: catalog::setting(&database, "accent").map_err(error)?,
            roots: catalog::list_roots(&database).map_err(error)?,
            theme: catalog::setting(&database, "theme")
                .map_err(error)?
                .unwrap_or("light".into()),
            guide: catalog::setting(&database, "guide")
                .map_err(error)?
                .unwrap_or("new".into()),
        })
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn photos(state: LibraryState<'_>, query: GalleryQuery) -> Result<PhotoPage, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::list_photos(&database, &query).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn memory_days(state: LibraryState<'_>, today: String) -> Result<Vec<catalog::MemoryDay>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || catalog::memory_days(&database, &today).map_err(error))
        .await.map_err(error)?
}

#[tauri::command]
async fn gallery_groups(
    state: LibraryState<'_>,
    query: GalleryQuery,
) -> Result<Vec<catalog::DayGroup>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::gallery_groups(&database, &query).map_err(error)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
async fn stack_batch(
    state: LibraryState<'_>,
    after: i64,
) -> Result<photobase_media::bursts::Batch, String> {
    let permit = state
        .thumbnails_media
        .clone()
        .acquire_owned()
        .await
        .map_err(error)?;
    let database = state.database.clone();
    let cache = state.cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        photobase_media::bursts::batch(&database, &cache, after).map_err(error)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
async fn stack_change(
    state: LibraryState<'_>,
    change: photobase_core::stacks::Change,
) -> Result<(), String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        photobase_core::stacks::change(&database, &change).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn portrait_for_photo(
    state: LibraryState<'_>,
    id: i64,
) -> Result<Option<photobase_core::portraits::Portrait>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        photobase_core::portraits::for_photo(&database, id).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn portrait_change(
    state: LibraryState<'_>,
    change: photobase_core::portraits::Change,
) -> Result<(), String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        photobase_core::portraits::change(&database, change).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn gallery_options(
    state: LibraryState<'_>,
    query: catalog::OptionsQuery,
) -> Result<Vec<catalog::FilterOption>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::gallery_options(&database, &query).map_err(error)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
async fn photo(state: LibraryState<'_>, id: i64) -> Result<PhotoItem, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || catalog::get_photo(&database, id).map_err(error))
        .await
        .map_err(error)?
}

#[tauri::command]
async fn existing_photo_ids(state: LibraryState<'_>, ids: Vec<i64>) -> Result<Vec<i64>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::existing_photo_ids(&database, &ids).map_err(error)
    })
        .await
        .map_err(error)?
}

#[tauri::command]
async fn photo_neighbors(
    state: LibraryState<'_>,
    id: i64,
    query: GalleryQuery,
) -> Result<catalog::PhotoNeighbors, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::photo_neighbors(&database, id, &query).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn roots(state: LibraryState<'_>) -> Result<Vec<PhotoRoot>, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || catalog::list_roots(&database).map_err(error))
        .await
        .map_err(error)?
}

#[tauri::command]
async fn choose_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Р”РѕР±Р°РІРёС‚СЊ РїР°РїРєСѓ СЃ С„РѕС‚РѕРіСЂР°С„РёСЏРјРё")
            .blocking_pick_folder()
            .map(|p| {
                p.into_path()
                    .map(|p| p.to_string_lossy().into_owned())
                    .map_err(error)
            })
            .transpose()
    })
    .await
    .map_err(error)?
}

#[tauri::command]
fn scan_status(state: State<'_, AppState>) -> scan_job::Status {
    state.scan.status()
}
#[tauri::command]
fn start_scan_job(
    app: tauri::AppHandle,
    state: LibraryState<'_>,
    paths: Vec<String>,
    mode: String,
    use_cache: bool,
) -> Result<scan_job::Status, String> {
    state
        .scan
        .start(
            state.database.clone(),
            state.cache.clone(),
            paths,
            mode,
            use_cache,
            state.faces.clone(),
            state.foreground.clone(),
            move |job_id| {
                let _ = app.emit("scan-catalog-updated", job_id);
            },
        )
        .map_err(error)
}
#[tauri::command]
fn start_scan(app: tauri::AppHandle, state: LibraryState<'_>, root: String) -> Result<scan_job::Status, String> {
    start_scan_job(app, state, vec![root], "discover".into(), true)
}
#[tauri::command]
fn control_scan(
    state: LibraryState<'_>,
    action: String,
    job_id: Option<u64>,
) -> Result<scan_job::Status, String> {
    state
        .scan
        .control_for(&action, job_id, &state.faces)
        .map_err(error)
}

#[tauri::command]
async fn preview(
    app: tauri::AppHandle,
    state: LibraryState<'_>,
    id: i64,
    edge: u32,
) -> Result<photobase_media::Preview, String> {
    let foreground = Foreground::new(&state.foreground);
    let semaphore = if edge <= 512 {
        Arc::clone(&state.thumbnails_media)
    } else {
        Arc::clone(&state.viewer_media)
    };
    let permit = semaphore.acquire_owned().await.map_err(error)?;
    let database = state.database.clone();
    let cache = state.cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _foreground = foreground;
        let _permit = permit;
        let preview = photobase_media::preview(&database, &cache, id, edge).map_err(error)?;
        if preview.capture_date_changed {
            let _ = app.emit("capture-date-updated", ());
        }
        if preview.stack_changed {
            let _ = app.emit("stacks-updated", ());
        }
        app.asset_protocol_scope()
            .allow_file(&preview.path)
            .map_err(error)?;
        Ok(preview)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn original(
    app: tauri::AppHandle,
    state: LibraryState<'_>,
    id: i64,
) -> Result<String, String> {
    let foreground = Foreground::new(&state.foreground);
    let permit = Arc::clone(&state.viewer_media)
        .acquire_owned()
        .await
        .map_err(error)?;
    let database = state.database.clone();
    let cache = state.cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _foreground = foreground;
        let _permit = permit;
        let path = photobase_media::original(&database, &cache, id).map_err(error)?;
        app.asset_protocol_scope()
            .allow_file(&path)
            .map_err(error)?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn favorite(state: LibraryState<'_>, id: i64, value: bool) -> Result<PhotoItem, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::set_favorite(&database, id, value).map_err(error)?;
        catalog::get_photo(&database, id).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn setting(state: LibraryState<'_>, key: String, value: String) -> Result<(), String> {
    if !matches!(key.as_str(), "theme" | "guide" | "accent" | "group_similar" | "hide_screenshots") {
        return Err("РќРµРёР·РІРµСЃС‚РЅР°СЏ РЅР°СЃС‚СЂРѕР№РєР°".into());
    }
    if key == "theme" && !matches!(value.as_str(), "light" | "dark") {
        return Err("РќРµРёР·РІРµСЃС‚РЅР°СЏ С‚РµРјР°".into());
    }
    if matches!(key.as_str(), "group_similar" | "hide_screenshots") && !matches!(value.as_str(), "true" | "false") {
        return Err("Р—РЅР°С‡РµРЅРёРµ РїРµСЂРµРєР»СЋС‡Р°С‚РµР»СЏ РґРѕР»Р¶РЅРѕ Р±С‹С‚СЊ true РёР»Рё false".into());
    }
    if key == "accent" {
        appearance::validate_accent(&value)?;
    }
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        catalog::set_setting(&database, &key, &value).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn storage_usage(state: LibraryState<'_>) -> Result<storage::StorageUsage, String> {
    let data = state
        .database
        .parent()
        .unwrap_or(&state.database)
        .to_path_buf();
    let cache = state.cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        storage::calculate_storage_usage(&data, &cache).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn clear_thumbnail_cache(
    state: LibraryState<'_>,
) -> Result<storage::StorageUsage, String> {
    if state.scan.status().active() {
        return Err("РќРµР»СЊР·СЏ РѕС‡РёСЃС‚РёС‚СЊ РєСЌС€ РІРѕ РІСЂРµРјСЏ Р°РєС‚РёРІРЅРѕРіРѕ СЃРєР°РЅРёСЂРѕРІР°РЅРёСЏ. РџСЂРёРѕСЃС‚Р°РЅРѕРІРёС‚Рµ РёР»Рё РѕСЃС‚Р°РЅРѕРІРёС‚Рµ СЃРєР°РЅРёСЂРѕРІР°РЅРёРµ.".into());
    }
    let thumb_permits = Arc::clone(&state.thumbnails_media)
        .acquire_many_owned(state.thumbnail_permits)
        .await
        .map_err(error)?;
    let viewer_permits = Arc::clone(&state.viewer_media)
        .acquire_many_owned(state.viewer_permits)
        .await
        .map_err(error)?;
    let video_permits = Arc::clone(&state.video_media)
        .acquire_many_owned(2)
        .await
        .map_err(error)?;
    let data = state
        .database
        .parent()
        .unwrap_or(&state.database)
        .to_path_buf();
    let cache = state.cache.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let _video_permits = video_permits;
        let _thumb_permits = thumb_permits;
        let _viewer_permits = viewer_permits;
        storage::clear_thumbnails(&cache).map_err(error)?;
        storage::calculate_storage_usage(&data, &cache).map_err(error)
    })
    .await
    .map_err(error)?
}

#[tauri::command]
async fn reset_catalog_data(
    state: State<'_, AppState>,
    duplicates: State<'_, duplicates::Duplicates>,
) -> Result<storage::StorageUsage, String> {
    let duplicate_edit = duplicates.lock_catalog_edit()?;
    let access = state.library_access.clone().write_owned().await;
    if state.library_needs_recovery.load(Ordering::Acquire) {
        return Err("Перезапустите Photo Roll, чтобы восстановить каталог.".into());
    }
    if state.scan.status().active() || state.faces.status().active() {
        return Err("Дождитесь окончания сканирования медиатеки и повторите сброс.".into());
    }
    duplicates.ensure_idle()?;
    let data = state
        .database
        .parent()
        .unwrap_or(&state.database)
        .to_path_buf();
    let cache = state.cache.clone();
    let database = state.database.clone();
    let scan = Arc::clone(&state.scan);
    let faces = Arc::clone(&state.faces);
    let duplicates = duplicates.inner().clone();
    let catalog_session = Arc::clone(&state.catalog_session);
    let needs_recovery = Arc::clone(&state.library_needs_recovery);

    tauri::async_runtime::spawn_blocking(move || {
        let _duplicate_edit = duplicate_edit;
        let _access = access;
        // The face worker may still be saving its final status after leaving "running".
        faces.join_finished().map_err(error)?;
        let mut session = catalog_session.lock().map_err(error)?;
        let settings = {
            let current = session.as_ref().ok_or("Не удалось открыть сессию каталога.")?;
            let mut query = current
                .prepare("SELECT key, value FROM settings")
                .map_err(error)?;
            let rows = query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(error)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(error)?
        };
        needs_recovery.store(true, Ordering::Release);
        drop(session.take());
        match storage::reset_data(&data, &settings) {
            Ok(fresh) => *session = Some(fresh),
            Err(error) => {
                if !storage::reset_pending(&data).unwrap_or(true) {
                    *session = Some(catalog::open_catalog_session(&database).map_err(|reopen| {
                        format!("{error} Не удалось открыть каталог ({reopen}). Перезапустите Photo Roll.")
                    })?);
                    needs_recovery.store(false, Ordering::Release);
                }
                return Err(error.to_string());
            }
        }
        needs_recovery.store(false, Ordering::Release);
        scan.reset(&faces);
        faces.reset();
        duplicates.invalidate();
        storage::calculate_storage_usage(&data, &cache).map_err(error)
    })
    .await
    .map_err(error)?
}

fn main() {
    let helper_args: Vec<_> = std::env::args_os().collect();
    if helper_args.get(1).is_some_and(|a| a == "--video-probe") {
        if helper_args.len() != 5 {
            std::process::exit(2);
        }
        let details = video_shell::probe(
            std::path::Path::new(&helper_args[2]),
            std::path::Path::new(&helper_args[4]),
        );
        let result = serde_json::to_vec(&details)
            .map_err(error)
            .and_then(|data| std::fs::write(&helper_args[3], data).map_err(error));
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    if let Some(mode @ ("--apply-update" | "--recover-update")) = helper_args.get(1).and_then(|arg| arg.to_str()) {
        update_install::helper(mode);
    }
    let installation = match update_install::enter(env!("CARGO_PKG_VERSION")) {
        Ok(Some(installation)) => installation,
        Ok(None) => return,
        Err(_) => {
            if !helper_args.iter().any(|arg| arg == "--background-check") {
                update_install::notify("Не удалось открыть папку Photo Roll или восстановить обновление.");
            }
            return;
        }
    };
    let mut context = tauri::generate_context!();
    // Isolated automated checks use a hidden WebView; no existing user window is touched.
    if std::env::args_os().any(|arg| arg == "--background-check") {
        for window in &mut context.config_mut().app.windows {
            window.visible = false;
            window.focus = false;
        }
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(installation)
        .manage(duplicates::Duplicates::default())
        .manage(video_native::NativeVideo::default())
        .setup(|app| {
            let args: Vec<_> = std::env::args_os().collect();
            let data = args
                .iter()
                .position(|s| s == "--data-dir")
                .and_then(|n| args.get(n + 1))
                .map(PathBuf::from)
                .unwrap_or(app.path().app_local_data_dir()?);
            std::fs::create_dir_all(&data)?;
            let library_lock = match update_install::lock_library(&data) {
                Ok(lock) => lock,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let installation = app.state::<update_install::Installation>();
                    if !installation.pending_boot && !args.iter().any(|arg| arg == "--background-check") {
                        update_install::notify("Эта медиатека уже открыта в другом окне Photo Roll.");
                    }
                    std::process::exit(0);
                }
                Err(error) => return Err(error.into()),
            };
            app.manage(library_lock);
            if let Err(error) = storage::recover_reset(&data) {
                if !args.iter().any(|arg| arg == "--background-check") {
                    update_install::notify(&format!("Не удалось восстановить каталог Photo Roll ({error}). Закройте программы, использующие файлы каталога, и запустите Photo Roll снова."));
                }
                return Err(error.into());
            }
            app.manage(offline_maps::OfflineMaps::new(data.join("offline-maps")));
            let database = data.join("catalog.sqlite");
            let catalog_session = catalog::open_catalog_session(&database)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let identities = data.join("faces.sqlite");
            drop(
                photobase_faces::people::PeopleStore::open(&identities, &database)
                    .map_err(|e| std::io::Error::other(e.to_string()))?,
            );
            app.asset_protocol_scope()
                .allow_directory(data.join("thumbnails").join("faces"), false)?;
            let assets = std::env::current_exe()?
                .parent()
                .ok_or("No executable directory")?
                .join("face-assets");
            let foreground = Arc::new(AtomicUsize::new(0));
            let faces = photobase_faces::queue::Queue::new(
                database.clone(),
                data.clone(),
                photobase_faces::queue::Assets::discover(assets),
                foreground.clone(),
            )
            .map_err(|e| std::io::Error::other(e.to_string()))?;
            let cpus = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            let thumb_permits = cpus.clamp(2, 4) as u32;
            let viewer_permits = 2u32;
            let faces_permits = 2u32;
            app.manage(AppState {
                database,
                catalog_session: Arc::new(Mutex::new(Some(catalog_session))),
                library_access: Arc::default(),
                library_needs_recovery: Arc::default(),
                default_data_directory: app.path().app_local_data_dir()?,
                cache: data.join("thumbnails"),
                identities,
                scan: Arc::new(scan_job::Job::default()),
                thumbnail_permits: thumb_permits,
                viewer_permits,
                thumbnails_media: Arc::new(tokio::sync::Semaphore::new(thumb_permits as usize)),
                viewer_media: Arc::new(tokio::sync::Semaphore::new(viewer_permits as usize)),
                faces_media: Arc::new(tokio::sync::Semaphore::new(faces_permits as usize)),
                faces: Arc::new(faces),
                foreground,
                video_media: Arc::new(tokio::sync::Semaphore::new(2)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            updates::check_update, updates::open_release_page, updates::install_update,
            support::support_draft, support::open_support_email, support::open_support_telegram,
            update_install::update_window_ready, update_install::update_outcome,
            duplicates::duplicate_status,
            duplicates::duplicate_start,
            duplicates::duplicate_cancel,
            duplicates::duplicate_groups,
            duplicates::duplicate_members,
            duplicates::duplicate_reveal,
            duplicates::duplicate_recycle,
            albums::album_list,
            albums::album_change,
            pins::pin_list,
            pins::pin_change,
            pins::pin_open,
            events::event_list,
            events::event_photos,
            events::event_change,
            videos::video_list,
            videos::video_count,
            videos::video_preview,
            videos::video_source,
            video_native::video_native_start,
            video_native::video_native_status,
            video_native::video_native_bounds,
            video_native::video_native_control,
            video_native::video_native_stop,
            videos::video_action,
            screenshots::screenshot_count,
            screenshots::screenshot_list,
            screenshots::screenshot_action,
            screenshots::screenshot_batch_trash,
            smart_folders::smart_folder_list,
            smart_folders::smart_folder_change,
            startup,
            photos,
            gallery_groups,
            places::places_viewport,
            places::places_extent,
            places::places_search,
            places::places_tile,
            places::places_clear_tiles,
            places::places_open_external,
            offline_maps::offline_regions,
            offline_maps::offline_suggestions,
            offline_maps::offline_status,
            offline_maps::offline_start,
            offline_maps::offline_cancel,
            offline_maps::offline_tile,
            offline_maps::offline_remove,
            memory_days,
            gallery_options,
            stack_batch,
            stack_change,
            portrait_for_photo,
            portrait_change,
            photo,
            existing_photo_ids,
            photo_neighbors,
            roots,
            choose_folder,
            start_scan,
            start_scan_job,
            scan_status,
            control_scan,
            preview,
            original,
            favorite,
            setting,
            face_status,
            start_faces,
            control_faces,
            people_query,
            people_change,
            face_image,
            storage_usage,
            clear_thumbnail_cache,
            reset_catalog_data
        ])
        .build(context)
        .expect("РќРµ СѓРґР°Р»РѕСЃСЊ Р·Р°РїСѓСЃС‚РёС‚СЊ Photo Roll")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                if let Some(state) = app.try_state::<AppState>() {
                    state.scan.shutdown(&state.faces);
                    state.faces.shutdown();
                }
            }
        });
}
