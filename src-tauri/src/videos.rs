use crate::{error, AppState};
use photobase_core::{videos as catalog, Result};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};
use tauri::{Manager, State};

pub fn poster_path(cache: &Path, v: &catalog::Video) -> PathBuf {
    cache.join(format!("video-{}-{}.jpg", v.id, v.content_revision))
}
pub fn prepare(database: &Path, cache: &Path, v: &catalog::Video) -> Result<catalog::Details> {
    catalog::verify(v)?;
    std::fs::create_dir_all(cache)?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let temp = cache.join(format!("video-{}-{unique}.tmp", v.id));
    let json = temp.with_extension("json.tmp");
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--video-probe")
        .arg(&v.path)
        .arg(&json)
        .arg(&temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let result = (|| -> Result<catalog::Details> {
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err("Обработчик видео завершился с ошибкой.".into());
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    "Обработка видео остановлена: превышено время ожидания 15 секунд.".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let details = serde_json::from_slice(&std::fs::read(&json)?)?;
        catalog::verify(v)?;
        if temp.exists() {
            std::fs::rename(&temp, poster_path(cache, v))?;
        }
        Ok(details)
    })();
    let _ = std::fs::remove_file(&temp);
    let _ = std::fs::remove_file(&json);
    let details = result.unwrap_or_else(|e| catalog::Details {
        issue: Some(e.to_string()),
        poster_issue: Some("Постер недоступен".into()),
        ..Default::default()
    });
    catalog::save(database, v, &details)?;
    Ok(details)
}
#[tauri::command]
pub async fn video_list(
    state: State<'_, AppState>,
    query: catalog::Query,
) -> std::result::Result<catalog::Page, String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || catalog::list(&db, &query).map_err(error))
        .await
        .map_err(error)?
}
#[tauri::command]
pub async fn video_count(state: State<'_, AppState>) -> std::result::Result<u64, String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || catalog::count(&db).map_err(error))
        .await
        .map_err(error)?
}
#[derive(Serialize)]
pub struct Preview {
    poster: Option<PathBuf>,
    details: catalog::Details,
}
#[tauri::command]
pub async fn video_preview(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> std::result::Result<Preview, String> {
    let db = state.database.clone();
    let cache = state.cache.clone();
    let permit = state
        .video_media
        .clone()
        .acquire_owned()
        .await
        .map_err(error)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let v = catalog::get(&db, id).map_err(error)?;
        catalog::verify(&v).map_err(error)?;
        let poster = poster_path(&cache, &v);
        let details = if v.metadata_state == "pending"
            || (!poster.exists() && v.details.as_ref().is_some_and(|d| d.poster_issue.is_none()))
        {
            prepare(&db, &cache, &v).map_err(error)?
        } else {
            v.details.unwrap_or_default()
        };
        let poster = poster.exists().then_some(poster);
        if let Some(path) = &poster {
            app.asset_protocol_scope().allow_file(path).map_err(error)?;
        }
        Ok(Preview { poster, details })
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn video_source(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> std::result::Result<PathBuf, String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let v = catalog::get(&db, id).map_err(error)?;
        catalog::verify(&v).map_err(error)?;
        app.asset_protocol_scope()
            .allow_file(&v.path)
            .map_err(error)?;
        Ok(v.path)
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn video_fallback_source(
    state: State<'_, AppState>,
    id: i64,
    start_seconds: f64,
) -> std::result::Result<String, String> {
    let db = state.database.clone();
    let jobs = state.video_fallback.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut map = jobs.lock().map_err(error)?;
        if let Some(old) = map.insert(id, cancelled.clone()) { old.store(true, Ordering::Relaxed); }
    }
    let permit = state.video_media.clone().acquire_owned().await.map_err(error)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let v = catalog::get(&db, id).map_err(error)?;
            catalog::verify(&v).map_err(error)?;
            let done_jobs = jobs.clone();
            let done_flag = cancelled.clone();
            crate::video_codec::playback(v, start_seconds, cancelled.clone(), move || {
                drop(permit);
                if let Ok(mut map) = done_jobs.lock() {
                    if map.get(&id).is_some_and(|flag| Arc::ptr_eq(flag, &done_flag)) { map.remove(&id); }
                }
            }).map_err(error)
        })();
        if result.is_err() {
            if let Ok(mut map) = jobs.lock() {
                if map.get(&id).is_some_and(|flag| Arc::ptr_eq(flag, &cancelled)) { map.remove(&id); }
            }
        }
        result
    }).await.map_err(error)?
}
#[tauri::command]
pub fn video_cancel_fallback(state: State<'_, AppState>, id: i64) {
    if let Ok(map) = state.video_fallback.lock() {
        if let Some(flag) = map.get(&id) { flag.store(true, Ordering::Relaxed); }
    }
}
#[tauri::command]
pub async fn video_action(
    state: State<'_, AppState>,
    id: i64,
    action: String,
    value: Option<bool>,
) -> std::result::Result<(), String> {
    let db = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if action == "favorite" {
            return catalog::favorite(&db, id, value.unwrap_or(false)).map_err(error);
        }
        let v = catalog::get(&db, id).map_err(error)?;
        catalog::verify(&v).map_err(error)?;
        match action.as_str() {
            "open" => crate::video_shell::open_system(&v.path).map_err(error),
            "reveal" => crate::video_shell::reveal(&v.path).map_err(error),
            _ => Err("Неизвестное действие".into()),
        }
    })
    .await
    .map_err(error)?
}
