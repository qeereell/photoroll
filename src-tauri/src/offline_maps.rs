use crate::{error, offline_archive as archive, LibraryState};
use photobase_core::catalog::{
    places::{self, Bounds},
    GalleryQuery,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{ipc::Response, State};
use tokio::{sync::watch, task::JoinSet};

const MIN_ZOOM: u8 = 8;
const AUTOMATIC_MIN_ZOOM: u8 = 12;
const MAX_ZOOM: u8 = 14;
const EDGE: u32 = 1 << MAX_ZOOM;
const MAX_TILES: u64 = 20_000;
const MAX_PAYLOAD: u64 = 512 * 1024 * 1024;
const AUTOMATIC_BUDGET: u64 = 256 * 1024 * 1024;
const RESERVE: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Area {
    x: u32,
    end_x: u32,
    y: u32,
    end_y: u32,
}

impl Area {
    fn new(bounds: Bounds) -> Result<Self, String> {
        let width = bounds.east - bounds.west;
        if !(0. ..=360.).contains(&width)
            || width == 0.
            || !(-90. ..=90.).contains(&bounds.south)
            || !(-90. ..=90.).contains(&bounds.north)
            || bounds.north <= bounds.south
        {
            return Err("Некорректные границы области карты.".into());
        }
        let x = (bounds.west + 180.).rem_euclid(360.) / 360. * f64::from(EDGE);
        let mercator_y = |latitude: f64| {
            let radians = latitude.clamp(-85.0511287798, 85.0511287798).to_radians();
            ((1. - radians.tan().asinh() / std::f64::consts::PI) / 2. * f64::from(EDGE))
                .clamp(0., f64::from(EDGE))
        };
        let y = mercator_y(bounds.north);
        let end_y = mercator_y(bounds.south);
        if end_y <= y {
            return Err("Эта область выходит за пределы данных карты.".into());
        }
        Ok(Self {
            x: x.floor() as u32,
            end_x: (x + width / 360. * f64::from(EDGE)).ceil() as u32,
            y: y.floor() as u32,
            end_y: end_y.ceil() as u32,
        })
    }

    fn id(self) -> String {
        format!("{}-{}-{}-{}", self.x, self.end_x, self.y, self.end_y)
    }

    fn coordinates(self, min_zoom: u8) -> Result<Vec<archive::Coordinate>, String> {
        let mut tiles = Vec::new();
        for z in min_zoom..=MAX_ZOOM {
            let shift = MAX_ZOOM - z;
            let x = self.x >> shift;
            let y = self.y >> shift;
            let end_x = ((self.end_x - 1) >> shift) + 1;
            let end_y = ((self.end_y - 1) >> shift) + 1;
            let width = (end_x - x).min(1 << z);
            if tiles.len() as u64 + u64::from(width) * u64::from(end_y - y) > MAX_TILES {
                return Err(
                    "Область слишком большая. Приблизьте карту или выберите меньший участок."
                        .into(),
                );
            }
            for row in y..end_y {
                for column in x..x + width {
                    tiles.push((z, column % (1 << z), row));
                }
            }
        }
        Ok(tiles)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Package {
    id: String,
    title: String,
    area: Area,
    count: usize,
    installed: u64,
    revision: String,
    compression: u8,
    #[serde(default = "legacy_min_zoom")]
    min_zoom: u8,
}

fn legacy_min_zoom() -> u8 { MIN_ZOOM }

#[derive(Serialize)]
pub struct Region {
    #[serde(flatten)]
    package: Package,
    bytes: u64,
}

#[derive(Serialize)]
pub struct Library {
    directory: PathBuf,
    regions: Vec<Region>,
}

#[derive(Clone, Default, Serialize)]
pub struct Status {
    phase: &'static str,
    done: usize,
    total: usize,
    message: String,
    region_id: String,
}

struct Job {
    status: Status,
    cancel: Option<watch::Sender<bool>>,
}

pub struct OfflineMaps {
    directory: PathBuf,
    job: Arc<Mutex<Job>>,
}

impl OfflineMaps {
    pub fn new(directory: PathBuf) -> Self {
        // The application holds the profile lock before cleaning interrupted files.
        if let Ok(entries) = fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name
                    .strip_suffix(".part.sqlite")
                    .or_else(|| name.strip_suffix(".part.sqlite-journal"))
                    .is_some_and(valid_id)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Self {
            directory,
            job: Arc::new(Mutex::new(Job {
                status: Status::default(),
                cancel: None,
            })),
        }
    }
}

fn valid_id(id: &str) -> bool {
    let id = id.strip_suffix("-auto").unwrap_or(id);
    id.len() <= 28
        && id.split('-').count() == 4
        && id
            .split('-')
            .all(|piece| !piece.is_empty() && piece.bytes().all(|byte| byte.is_ascii_digit()))
}

fn read_db(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn package(path: &Path) -> Result<Package, String> {
    let db = read_db(path).map_err(error)?;
    let json: String = db
        .query_row("SELECT document FROM region", [], |row| row.get(0))
        .map_err(error)?;
    serde_json::from_str(&json).map_err(error)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(error)?
}

#[tauri::command]
pub async fn offline_regions(state: State<'_, OfflineMaps>) -> Result<Library, String> {
    let directory = state.directory.clone();
    blocking(move || {
        let mut regions = Vec::new();
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(failure) => return Err(error(failure)),
        };
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            let Some(id) = path
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|id| valid_id(id))
            else {
                continue;
            };
            if path
                .extension()
                .is_none_or(|extension| extension != "sqlite")
            {
                continue;
            }
            if let (Ok(package), Ok(metadata)) = (package(&path), entry.metadata()) {
                if package.id == id {
                    regions.push(Region {
                        package,
                        bytes: metadata.len(),
                    });
                }
            }
        }
        regions.sort_by(|a, b| {
            b.package
                .installed
                .cmp(&a.package.installed)
                .then_with(|| a.package.id.cmp(&b.package.id))
        });
        Ok(Library { directory, regions })
    })
    .await
}

#[tauri::command]
pub async fn offline_suggestions(
    state: LibraryState<'_>,
    query: GalleryQuery,
    automatic: Option<bool>,
) -> Result<Vec<places::OfflineSuggestion>, String> {
    let database = state.database.clone();
    blocking(move || places::offline_suggestions(&database, query, automatic.unwrap_or(false)).map_err(error)).await
}

#[tauri::command]
pub fn offline_status(state: State<'_, OfflineMaps>) -> Result<Status, String> {
    Ok(state.job.lock().map_err(error)?.status.clone())
}

#[tauri::command]
pub fn offline_cancel(state: State<'_, OfflineMaps>) -> Result<(), String> {
    let job = state.job.lock().map_err(error)?;
    if let Some(cancel) = &job.cancel {
        cancel.send_replace(true);
    }
    Ok(())
}

#[tauri::command]
pub fn offline_start(
    state: State<'_, OfflineMaps>,
    bounds: Bounds,
    title: String,
    automatic: Option<bool>,
) -> Result<Status, String> {
    let area = Area::new(bounds)?;
    let automatic = automatic.unwrap_or(false);
    let coordinates = area.coordinates(if automatic { AUTOMATIC_MIN_ZOOM } else { MIN_ZOOM })?;
    let id = if automatic { format!("{}-auto", area.id()) } else { area.id() };
    let mut job = state.job.lock().map_err(error)?;
    if job.cancel.is_some() {
        return Err("Дождитесь завершения текущей загрузки.".into());
    }
    let directory = state.directory.clone();
    let title: String = title
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    let final_path = directory.join(format!("{id}.sqlite"));
    if final_path.is_file() {
        package(&final_path).map_err(|_| {
            "Пакет повреждён. Удалите его файл из папки офлайн-карт и повторите загрузку."
                .to_string()
        })?;
        job.status = Status {
            phase: "installed",
            message: "Эта область уже скачана.".into(),
            region_id: id,
            ..Status::default()
        };
        return Ok(job.status.clone());
    }
    let (sender, mut stop) = watch::channel(false);
    job.cancel = Some(sender);
    job.status = Status {
        phase: "index",
        region_id: id.clone(),
        ..Status::default()
    };
    let shared = state.job.clone();
    tauri::async_runtime::spawn(async move {
        let result = download(
            &directory,
            &final_path,
            area,
            id,
            title,
            coordinates,
            &shared,
            &mut stop,
            automatic,
        )
        .await;
        if let Ok(mut job) = shared.lock() {
            job.cancel = None;
            job.status.phase = match &result {
                Ok(()) => "installed",
                Err(message) if message == archive::CANCELLED => "cancelled",
                Err(_) => "failed",
            };
            job.status.message = result
                .err()
                .unwrap_or_else(|| "Офлайн-карта скачана.".into());
        }
    });
    Ok(job.status.clone())
}

fn automatic_room(directory: &Path, required: u64) -> Result<(), String> {
    let mut remaining = AUTOMATIC_BUDGET;
    for entry in fs::read_dir(directory).map_err(error)? {
        let entry = entry.map_err(error)?;
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "sqlite")
            && path.file_stem().and_then(|name| name.to_str()).is_some_and(valid_id)
        {
            remaining = remaining.saturating_sub(entry.metadata().map_err(error)?.len());
        }
    }
    if required > remaining {
        return Err("Достигнут лимит автозагрузки карт (256 МиБ).".into());
    }
    Ok(())
}

fn ensure_space(directory: &Path, required: u64) -> Result<(), String> {
    if available_space(directory).map_err(error)? < required {
        return Err(
            "На диске недостаточно места для карты. Освободите место и повторите загрузку.".into(),
        );
    }
    Ok(())
}

#[cfg(windows)]
fn available_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    unsafe {
        GetDiskFreeSpaceExW(
            windows::core::PCWSTR(path.as_ptr()),
            Some(&mut available),
            None,
            None,
        )
        .map_err(io::Error::other)?;
    }
    Ok(available)
}

struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

async fn download(
    directory: &Path,
    final_path: &Path,
    area: Area,
    id: String,
    title: String,
    coordinates: Vec<archive::Coordinate>,
    job: &Mutex<Job>,
    stop: &mut watch::Receiver<bool>,
    automatic: bool,
) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(error)?;
    ensure_space(directory, RESERVE)?;
    if automatic {
        automatic_room(directory, 1)?;
    }
    let archive = Arc::new(archive::cancellable(stop, archive::Archive::open()).await?);
    let tiles = archive
        .plan(coordinates, stop, |done, total| {
            if let Ok(mut job) = job.lock() {
                job.status.done = done;
                job.status.total = total;
            }
        })
        .await?;
    let count = tiles.len();
    if count == 0 {
        return Err("В выбранной области нет данных для офлайн-карты.".into());
    }
    let payload: u64 = tiles.iter().map(|tile| tile.length).sum();
    if payload > MAX_PAYLOAD {
        return Err("Слишком много данных для одного пакета. Выберите меньшую область.".into());
    }
    // Conservative budget for SQLite overflow pages and the index. The UI shows
    // the actual file length only after commit, never this allocation budget.
    let estimate = payload + count as u64 * 8192;
    ensure_space(directory, estimate + RESERVE)?;
    if automatic {
        automatic_room(directory, estimate)?;
    }
    {
        let mut job = job.lock().map_err(error)?;
        job.status.phase = "download";
        job.status.done = 0;
        job.status.total = count;
    }
    let staging = Staging(directory.join(format!("{id}.part.sqlite")));
    match fs::remove_file(&staging.0) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(failure) => return Err(error(failure)),
    }
    let db = Connection::open(&staging.0).map_err(error)?;
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=FULL;
        BEGIN;
        CREATE TABLE region(document TEXT NOT NULL);
        CREATE TABLE tiles(z INTEGER, x INTEGER, y INTEGER, data BLOB NOT NULL,
            PRIMARY KEY(z,x,y)) WITHOUT ROWID;",
    )
    .map_err(error)?;
    let mut batches = archive::batches(tiles).into_iter();
    let mut requests = JoinSet::new();
    let mut done = 0;
    while done < count {
        while requests.len() < archive::PARALLEL_REQUESTS {
            let Some((start, end, tiles)) = batches.next() else {
                break;
            };
            let archive = archive.clone();
            requests.spawn(async move {
                archive
                    .range(start, end - start)
                    .await
                    .map(|bytes| (start, tiles, bytes))
            });
        }
        let (start, tiles, bytes) = archive::cancellable(stop, async {
            requests
                .join_next()
                .await
                .ok_or("Не все части карты получены.")?
                .map_err(error)?
        })
        .await?;
        {
            let mut statement = db
                .prepare_cached("INSERT INTO tiles VALUES (?1,?2,?3,?4)")
                .map_err(error)?;
            for tile in tiles {
                let offset = (tile.offset - start) as usize;
                statement
                    .execute(params![
                        tile.z,
                        tile.x,
                        tile.y,
                        &bytes[offset..offset + tile.length as usize]
                    ])
                    .map_err(error)?;
                done += 1;
            }
        }
        job.lock().map_err(error)?.status.done = done;
        ensure_space(directory, RESERVE)?;
    }
    let installed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let package = Package {
        id,
        title,
        area,
        count,
        installed,
        revision: archive.revision.clone(),
        compression: archive.compression,
        min_zoom: if automatic { AUTOMATIC_MIN_ZOOM } else { MIN_ZOOM },
    };
    db.execute(
        "INSERT INTO region VALUES (?1)",
        [serde_json::to_string(&package).map_err(error)?],
    )
    .map_err(error)?;
    db.execute_batch("COMMIT").map_err(error)?;
    drop(db);
    if automatic {
        automatic_room(directory, fs::metadata(&staging.0).map_err(error)?.len())?;
    }
    // Serialize the last cancellation check with publication.
    let _job = job.lock().map_err(error)?;
    if *stop.borrow() {
        return Err(archive::CANCELLED.into());
    }
    fs::rename(&staging.0, final_path).map_err(error)
}

#[tauri::command]
pub async fn offline_tile(
    state: State<'_, OfflineMaps>,
    region_ids: Vec<String>,
    z: u8,
    x: u32,
    y: u32,
) -> Result<Response, String> {
    if !(MIN_ZOOM..=MAX_ZOOM).contains(&z) || x >= 1 << z || y >= 1 << z {
        return Err("Некорректный тайл офлайн-карты.".into());
    }
    let directory = state.directory.clone();
    blocking(move || {
        for id in region_ids.into_iter().take(64).filter(|id| valid_id(id)) {
            let path = directory.join(format!("{id}.sqlite"));
            if !path.is_file() { continue; }
            let db = read_db(&path).map_err(error)?;
            let bytes: Option<(Vec<u8>, String)> = db.query_row(
                "SELECT tiles.data, region.document FROM tiles, region WHERE z=?1 AND x=?2 AND y=?3",
                params![z, x, y], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional().map_err(error)?;
            if let Some((bytes, json)) = bytes {
                let package: Package = serde_json::from_str(&json).map_err(error)?;
                let tile = archive::decode(&bytes, package.compression, 8 * 1024 * 1024)?;
                return Ok(Response::new(tile));
            }
        }
        Ok(Response::new(Vec::new()))
    }).await
}

#[tauri::command]
pub fn offline_remove(state: State<'_, OfflineMaps>, id: String) -> Result<(), String> {
    if !valid_id(&id) {
        return Err("Неизвестный регион.".into());
    }
    fs::remove_file(state.directory.join(format!("{id}.sqlite"))).map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_date_line_and_rejects_world_sized_download() {
        let area = Area::new(Bounds {
            west: 179.99,
            east: 180.01,
            south: -17.51,
            north: -17.49,
        })
        .unwrap();
        let coordinates = area.coordinates(MIN_ZOOM).unwrap();
        assert!(coordinates
            .iter()
            .any(|&(z, x, _)| z == MAX_ZOOM && x == EDGE - 1));
        assert!(coordinates.iter().any(|&(z, x, _)| z == MAX_ZOOM && x == 0));
        assert_eq!(
            coordinates
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            coordinates.len(),
        );
        let world = Area::new(Bounds {
            west: -180.,
            east: 180.,
            south: -85.,
            north: 85.,
        })
        .unwrap();
        assert!(world.coordinates(MIN_ZOOM).unwrap_err().contains("слишком большая"));
    }

    #[test]
    fn reports_insufficient_space_before_creating_a_package() {
        let temporary = std::env::temp_dir();
        assert!(ensure_space(&temporary, u64::MAX)
            .unwrap_err()
            .contains("недостаточно места"));
    }

    #[test]
    fn automatic_budget_counts_only_completed_map_files() {
        let directory = std::env::temp_dir().join(format!("photo-roll-map-budget-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let complete = directory.join("1-2-3-4.sqlite");
        let partial = directory.join("1-2-3-4.part.sqlite");
        fs::write(&complete, [0; 128]).unwrap();
        fs::write(&partial, [0; 256]).unwrap();
        let within_budget = automatic_room(&directory, AUTOMATIC_BUDGET - 128);
        let over_budget = automatic_room(&directory, AUTOMATIC_BUDGET - 127);
        fs::remove_file(complete).unwrap();
        fs::remove_file(partial).unwrap();
        fs::remove_dir(directory).unwrap();
        assert!(within_budget.is_ok());
        assert!(over_budget.is_err());
    }
}
