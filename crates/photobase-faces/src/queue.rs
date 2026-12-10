//! Bounded desktop worker. Snapshot lives on disk, never in an archive-sized Vec.
use crate::{store::FaceStore, Engine, MODEL_HASHES, PIPELINE_KEY};
use photobase_core::{
    catalog::{self, PhotoItem},
    Result,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RootProgress {
    pub id: i64,
    pub total: u64,
    pub processed: u64,
    pub errors: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub status: String,
    pub total: u64,
    pub processed: u64,
    pub analyzed: u64,
    pub cached: u64,
    pub errors: u64,
    pub faces: u64,
    pub elapsed_ms: u64,
    pub issues: Vec<String>,
    #[serde(default)]
    pub roots: Vec<RootProgress>,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            status: "idle".into(),
            total: 0,
            processed: 0,
            analyzed: 0,
            cached: 0,
            errors: 0,
            faces: 0,
            elapsed_ms: 0,
            issues: Vec::new(),
            roots: Vec::new(),
        }
    }
}
impl Status {
    pub fn active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "starting" | "running" | "pausing" | "paused" | "cancelling"
        )
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Assets {
    pub directory: PathBuf,
    pub available: bool,
    pub missing: Vec<String>,
}
impl Assets {
    /// Only inspect files here. No model deserialization or runtime loading on startup.
    pub fn discover(directory: PathBuf) -> Self {
        let mut names = vec![
            "onnxruntime.dll",
            "onnxruntime_providers_shared.dll",
            "LICENSE-onnxruntime.txt",
            "ThirdPartyNotices.txt",
            "manifest.json",
            "face_detection_yunet.LICENSE",
            "face_recognition_sface.LICENSE",
            "../msvcp140.dll",
            "../msvcp140_1.dll",
            "../vcruntime140.dll",
            "../vcruntime140_1.dll",
            "../LICENSE-vc-runtime.txt",
        ];
        names.extend(MODEL_HASHES.iter().map(|(name, _)| *name));
        let missing = names
            .into_iter()
            .filter(|name| !directory.join(name).is_file())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Self {
            available: missing.is_empty(),
            directory,
            missing,
        }
    }
}

#[derive(Default)]
struct Flags {
    paused: bool,
    cancelled: bool,
}
struct Shared {
    flags: Mutex<Flags>,
    changed: Condvar,
    status: Mutex<Status>,
    foreground: Arc<AtomicUsize>,
}
impl Shared {
    fn checkpoint(&self) -> bool {
        let mut flags = self.flags.lock().unwrap();
        loop {
            if flags.cancelled {
                return false;
            }
            if flags.paused {
                self.status.lock().unwrap().status = "paused".into();
            } else if self.foreground.load(Ordering::Acquire) == 0 {
                return true;
            }
            flags = self
                .changed
                .wait_timeout(flags, Duration::from_millis(30))
                .unwrap()
                .0;
        }
    }
}

pub struct Queue {
    database: PathBuf,
    data: PathBuf,
    assets: Assets,
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    closing: AtomicBool,
}
impl Queue {
    pub fn new(
        database: PathBuf,
        data: PathBuf,
        assets: Assets,
        foreground: Arc<AtomicUsize>,
    ) -> Result<Self> {
        fs::create_dir_all(&data)?;
        let connection = queue_db(&data)?;
        let mut status: Status = connection
            .query_row("SELECT value FROM queue_status WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        if status.active() {
            status.status = "interrupted".into();
        }
        persist(&connection, &status)?;
        Ok(Self {
            database,
            data,
            assets,
            shared: Arc::new(Shared {
                flags: Mutex::new(Flags::default()),
                changed: Condvar::new(),
                status: Mutex::new(status),
                foreground,
            }),
            worker: Mutex::new(None),
            closing: AtomicBool::new(false),
        })
    }
    pub fn assets(&self) -> Assets {
        Assets::discover(self.assets.directory.clone())
    }
    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }
    pub fn start(&self) -> Result<Status> {
        self.start_selected(Vec::new(), true)
    }
    pub fn start_selected(&self, roots: Vec<i64>, use_cache: bool) -> Result<Status> {
        let mut worker = self.worker.lock().unwrap();
        if self.closing.load(Ordering::Acquire) {
            return Err("Приложение завершает работу".into());
        }
        if self.status().active() {
            return Err("Анализ уже выполняется".into());
        }
        let assets = self.assets();
        if !assets.available {
            return Err(format!(
                "Компоненты анализа отсутствуют: {}",
                assets.missing.join(", ")
            )
            .into());
        }
        if let Some(previous) = worker.take() {
            previous.join().map_err(|_| "Face worker panicked")?;
        }
        *self.shared.flags.lock().unwrap() = Flags::default();
        *self.shared.status.lock().unwrap() = Status {
            status: "starting".into(),
            ..Default::default()
        };
        let (database, data, shared) = (
            self.database.clone(),
            self.data.clone(),
            self.shared.clone(),
        );
        *worker = Some(
            thread::Builder::new()
                .name("face-analysis".into())
                .spawn(move || {
                    let started = Instant::now();
                    let result = run(
                        &database, &data, &assets, &shared, started, &roots, use_cache,
                    );
                    let cancelled = shared.flags.lock().unwrap().cancelled;
                    let mut status = shared.status.lock().unwrap();
                    status.elapsed_ms = started.elapsed().as_millis() as u64;
                    status.status = if cancelled {
                        "cancelled"
                    } else if result.is_err() {
                        "failed"
                    } else if status.errors > 0 {
                        "partial"
                    } else {
                        "completed"
                    }
                    .into();
                    if let Err(err) = result {
                        issue(&mut status, err.to_string());
                    }
                    let snapshot = status.clone();
                    drop(status);
                    if let Err(err) =
                        queue_db(&data).and_then(|connection| persist(&connection, &snapshot))
                    {
                        let mut status = shared.status.lock().unwrap();
                        status.status = "failed".into();
                        issue(
                            &mut status,
                            format!("Не удалось сохранить состояние очереди: {err}"),
                        );
                    }
                })
                .inspect_err(|err| {
                    let mut status = self.shared.status.lock().unwrap();
                    status.status = "failed".into();
                    issue(&mut status, err.to_string());
                })?,
        );
        Ok(self.status())
    }
    pub fn control(&self, action: &str) -> Result<Status> {
        // Always lock flags before status (the worker uses the same order).
        let mut flags = self.shared.flags.lock().unwrap();
        let mut status = self.shared.status.lock().unwrap();
        if !matches!(action, "pause" | "resume" | "cancel") {
            return Err("Неизвестное действие".into());
        }
        if status.active() && !flags.cancelled {
            match action {
                "pause" => {
                    flags.paused = true;
                    status.status = "pausing".into();
                }
                "resume" => {
                    flags.paused = false;
                    status.status = "running".into();
                }
                _ => {
                    flags.cancelled = true;
                    flags.paused = false;
                    status.status = "cancelling".into();
                }
            }
            self.shared.changed.notify_all();
        }
        Ok(status.clone())
    }
    pub fn join_finished(&self) -> Result<()> {
        if let Some(worker) = self.worker.lock().unwrap().take() {
            worker.join().map_err(|_| "Face worker panicked")?;
        }
        Ok(())
    }
    pub fn reset(&self) {
        *self.shared.flags.lock().unwrap() = Flags::default();
        *self.shared.status.lock().unwrap() = Status::default();
    }
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        let mut worker = self.worker.lock().unwrap();
        let _ = self.control("cancel");
        if let Some(worker) = worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn queue_db(data: &Path) -> Result<Connection> {
    let connection = Connection::open(data.join("face-queue.sqlite"))?;
    connection.busy_timeout(Duration::from_secs(3))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.execute_batch("CREATE TABLE IF NOT EXISTS queue_status(id INTEGER PRIMARY KEY,value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS queue_items(id INTEGER PRIMARY KEY,path TEXT NOT NULL,size_bytes INTEGER NOT NULL,modified_ns TEXT NOT NULL,content_revision INTEGER NOT NULL);")?;
    Ok(connection)
}
fn persist(connection: &Connection, status: &Status) -> Result<()> {
    connection.execute(
        "INSERT INTO queue_status VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(status)?],
    )?;
    Ok(())
}
fn issue(status: &mut Status, error: String) {
    status.errors += 1;
    if status.issues.len() == 5 {
        status.issues.remove(0);
    }
    status.issues.push(error);
}
fn current(database: &Path, photo: &PhotoItem) -> Result<PhotoItem> {
    let metadata = fs::metadata(&photo.path)?;
    let modified = match metadata.modified()?.duration_since(UNIX_EPOCH) {
        Ok(value) => value.as_nanos().to_string(),
        Err(error) => format!("-{}", error.duration().as_nanos()),
    };
    let indexed = catalog::get_photo(database, photo.id)?;
    if metadata.len() != photo.size_bytes
        || modified != photo.modified_ns
        || indexed.content_revision != photo.content_revision
        || indexed.modified_ns != photo.modified_ns
        || indexed.size_bytes != photo.size_bytes
        || indexed.path != photo.path
    {
        return Err("Файл изменился. Обновите подключённую папку и повторите анализ".into());
    }
    Ok(indexed)
}
fn run(
    database: &Path,
    data: &Path,
    assets: &Assets,
    shared: &Shared,
    started: Instant,
    roots: &[i64],
    use_cache: bool,
) -> Result<()> {
    let connection = queue_db(data)?;
    // One SQLite snapshot of connected, available photos, deduplicated across roots.
    connection.execute(
        "ATTACH DATABASE ?1 AS catalog",
        [database.to_string_lossy().as_ref()],
    )?;
    connection.execute_batch("CREATE TEMP TABLE selected_roots(id INTEGER PRIMARY KEY);")?;
    for id in roots {
        connection.execute("INSERT OR IGNORE INTO selected_roots VALUES(?1)", [id])?;
    }
    connection.execute_batch("BEGIN; DELETE FROM queue_items;
        INSERT INTO queue_items SELECT id,path,size_bytes,modified_ns,content_revision FROM catalog.photos p
        WHERE EXISTS(SELECT 1 FROM catalog.root_files r WHERE r.photo_id=p.id AND r.available=1 AND (NOT EXISTS(SELECT 1 FROM selected_roots) OR r.root_id IN (SELECT id FROM selected_roots))); 
        CREATE TEMP TABLE memberships AS SELECT r.photo_id,r.root_id FROM catalog.root_files r JOIN queue_items q ON q.id=r.photo_id WHERE r.available=1 AND (NOT EXISTS(SELECT 1 FROM selected_roots) OR r.root_id IN (SELECT id FROM selected_roots));
        COMMIT;
        DETACH DATABASE catalog;")?;
    shared.status.lock().unwrap().total = u64::try_from(connection.query_row(
        "SELECT COUNT(*) FROM queue_items",
        [],
        |r| r.get::<_, i64>(0),
    )?)?;
    {
        let mut stmt =
            connection.prepare("SELECT root_id,COUNT(*) FROM memberships GROUP BY root_id")?;
        shared.status.lock().unwrap().roots = stmt
            .query_map([], |r| {
                Ok(RootProgress {
                    id: r.get(0)?,
                    total: r.get::<_, i64>(1)? as u64,
                    processed: 0,
                    errors: 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    let snapshot = shared.status.lock().unwrap().clone();
    persist(&connection, &snapshot)?;
    let mut store = FaceStore::open(&data.join("faces.sqlite"))?;
    let mut engine = None;
    let inference_threads = if thread::available_parallelism().is_ok_and(|cpus| cpus.get() >= 8) {
        2
    } else {
        1
    };
    let mut cursor = 0;
    let mut last_persist = Instant::now();
    let thumbnails_dir = data.join("thumbnails");

    // Periodic cleanup of viewer 2048 previews to keep disk usage strictly bounded (1 GiB budget).
    let _ = photobase_media::cleanup_preview_cache(&thumbnails_dir, 1024 * 1024 * 1024);

    loop {
        if !shared.checkpoint() {
            break;
        }
        let mut statement = connection.prepare("SELECT id,path,size_bytes,modified_ns,content_revision FROM queue_items WHERE id>?1 ORDER BY id LIMIT 32")?;
        let page = statement
            .query_map([cursor], |r| {
                Ok(PhotoItem {
                    stack: None,
                    portrait_other_id: None,
                    capture_day: None,
                    id: r.get(0)?,
                    path: PathBuf::from(r.get::<_, String>(1)?),
                    size_bytes: r.get::<_, i64>(2)? as u64,
                    modified_ns: r.get(3)?,
                    source_stamp: None,
                    content_revision: r.get(4)?,
                    favorite: false,
                    details: None,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if page.is_empty() {
            break;
        }
        for photo in page {
            if !shared.checkpoint() {
                return Ok(());
            }
            {
                let flags = shared.flags.lock().unwrap();
                if !flags.paused && !flags.cancelled {
                    shared.status.lock().unwrap().status = "running".into();
                }
            }
            let mut load_failed = false;
            let mut timing = photobase_media::profile::Timer::analysis(photo.id, "faces");
            let result = (|| -> Result<Option<(bool, usize)>> {
                if let Some(face_count) = store
                    .count_faces(&photo, PIPELINE_KEY)?
                    .filter(|_| use_cache)
                {
                    current(database, &photo)?;
                    return Ok(Some((true, face_count)));
                }
                let photo = current(database, &photo)?;
                if engine.is_none() {
                    timing.begin("model_load");
                    match Engine::load(
                        &assets.directory.join("onnxruntime.dll"),
                        &assets.directory,
                        inference_threads,
                    ) {
                        Ok(value) => engine = Some(value),
                        Err(err) => {
                            load_failed = true;
                            return Err(err);
                        }
                    }
                }
                if !shared.checkpoint() {
                    return Ok(None);
                }
                // Decode in memory up to 2048 bounding box. No JPEG round-trip to disk.
                timing.begin("source");
                let (decoded, _) = photobase_media::decode_photo(database, &photo, 2048)?;
                if !shared.checkpoint() {
                    return Ok(None);
                }
                // Opportunistically write the gallery 512 thumbnail if missing.
                timing.begin("thumbnail");
                let _ = photobase_media::ensure_512_thumbnail(
                    &thumbnails_dir,
                    &photo,
                    &decoded,
                );
                if !shared.checkpoint() {
                    return Ok(None);
                }
                timing.begin("prepare");
                let rgb = decoded.into_rgb8();
                let analysis = engine.as_mut().unwrap().analyze_timed(&rgb, &mut timing)?;
                timing.begin("checkpoint");
                if !shared.checkpoint() {
                    return Ok(None);
                }
                timing.begin("write");
                current(database, &photo)?;
                store.save_current(database, &photo, PIPELINE_KEY, &analysis)?;
                Ok(Some((false, analysis.faces.len())))
            })();
            if load_failed {
                return result.map(|_| ());
            }
            if let Ok(Some((cached, _))) = &result {
                timing.success(*cached);
            }
            timing.begin("progress");
            if matches!(&result, Ok(None)) {
                return Ok(());
            }
            let failed = result.is_err();
            let memberships = {
                let mut stmt =
                    connection.prepare("SELECT root_id FROM memberships WHERE photo_id=?1")?;
                let rows = stmt
                    .query_map([photo.id], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            let mut status = shared.status.lock().unwrap();
            for root in &mut status.roots {
                if memberships.contains(&root.id) {
                    root.processed += 1;
                    if failed {
                        root.errors += 1;
                    }
                }
            }
            match result {
                Ok(Some((cached, count))) => {
                    if cached {
                        status.cached += 1;
                    } else {
                        status.analyzed += 1;
                    }
                    status.faces += count as u64;
                }
                Ok(None) => return Ok(()),
                Err(err) => issue(&mut status, format!("{}: {err}", photo.path.display())),
            }
            status.processed += 1;
            status.elapsed_ms = started.elapsed().as_millis() as u64;
            let should_persist = last_persist.elapsed() >= Duration::from_millis(1000)
                || status.processed == status.total;
            if should_persist {
                let snapshot = status.clone();
                drop(status);
                persist(&connection, &snapshot)?;
                last_persist = Instant::now();
            } else {
                drop(status);
            }
            cursor = photo.id;
            // Foreground work takes priority at each checkpoint. Yield between images
            // without a fixed delay. ORT's idle threads also do not spin.
            timing.begin("pacing");
            thread::yield_now();
        }
    }
    // Final status persistence
    let snapshot = shared.status.lock().unwrap().clone();
    persist(&connection, &snapshot)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Analysis;
    use photobase_core::{catalog::GalleryQuery, scan_folder, ScanControl};

    struct Fixture {
        directory: PathBuf,
        root: PathBuf,
        data: PathBuf,
        database: PathBuf,
        assets: Assets,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "face-queue-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let root = directory.join("originals");
            let data = directory.join("data");
            fs::create_dir_all(&root).unwrap();
            fs::create_dir_all(&data).unwrap();
            let database = data.join("catalog.sqlite");
            for n in 0..70 {
                fs::write(root.join(format!("photo-{n}.jpg")), [1]).unwrap();
            }
            scan_folder(&root, &database, &ScanControl::default(), |_| {}).unwrap();
            // Empty cached detections are valid results and require no runtime at all.
            let page = catalog::list_photos(
                &database,
                &GalleryQuery {
                    limit: 100,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut store = FaceStore::open(&data.join("faces.sqlite")).unwrap();
            for photo in page.items {
                store
                    .save(
                        &photo,
                        PIPELINE_KEY,
                        &Analysis {
                            width: 1,
                            height: 1,
                            faces: Vec::new(),
                            detection_ms: 0.0,
                            recognition_ms: 0.0,
                        },
                    )
                    .unwrap();
            }
            let assets_path = directory.join("assets");
            fs::create_dir_all(&assets_path).unwrap();
            let missing = Assets::discover(assets_path.clone()).missing;
            for name in missing {
                fs::write(assets_path.join(name), b"not a model or runtime").unwrap();
            }
            Self {
                directory,
                root,
                data,
                database,
                assets: Assets::discover(assets_path),
            }
        }
        fn queue(&self, foreground: Arc<AtomicUsize>) -> Queue {
            Queue::new(
                self.database.clone(),
                self.data.clone(),
                self.assets.clone(),
                foreground,
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.directory).unwrap();
        }
    }
    fn wait(queue: &Queue, predicate: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = queue.status();
            if predicate(&status) {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Timed out: {status:?}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn disk_pages_deduplicate_roots_and_reuse_zero_face_results_without_loading_models() {
        let f = Fixture::new();
        let connection = Connection::open(&f.database).unwrap();
        connection
            .execute("INSERT INTO roots(path) VALUES('overlapping-root')", [])
            .unwrap();
        connection.execute("INSERT INTO root_files(root_id,photo_id,seen_scan_id,available) SELECT (SELECT MAX(id) FROM roots),photo_id,seen_scan_id,available FROM root_files", []).unwrap();
        drop(connection);
        let q = f.queue(Arc::new(AtomicUsize::new(0)));
        q.start().unwrap();
        let s = wait(&q, |s| !s.active());
        assert_eq!(s.status, "completed");
        assert_eq!(
            (s.total, s.processed, s.cached, s.analyzed, s.errors),
            (70, 70, 70, 0, 0)
        );
        q.shutdown();
        let q = f.queue(Arc::new(AtomicUsize::new(0)));
        assert_eq!(q.status().processed, 70);
        q.start().unwrap();
        assert_eq!(wait(&q, |s| !s.active()).cached, 70);
        q.shutdown();
    }
    #[test]
    fn pause_resume_cancel_shutdown_and_restart_keep_completed_work() {
        let f = Fixture::new();
        let foreground = Arc::new(AtomicUsize::new(1));
        let q = f.queue(foreground.clone());
        q.start().unwrap();
        assert!(q.start().is_err());
        q.control("pause").unwrap();
        wait(&q, |s| s.status == "paused");
        foreground.store(0, Ordering::Release);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(q.status().processed, 0);
        q.control("resume").unwrap();
        let s = wait(&q, |s| !s.active());
        assert_eq!(s.cached, 70);
        foreground.store(1, Ordering::Release);
        q.start().unwrap();
        q.control("pause").unwrap();
        wait(&q, |s| s.status == "paused");
        let now = Instant::now();
        q.shutdown();
        assert!(now.elapsed() < Duration::from_secs(1));
        assert_eq!(q.status().status, "cancelled");
        assert!(q.start().is_err());
        let q = f.queue(Arc::new(AtomicUsize::new(0)));
        q.start().unwrap();
        assert_eq!(wait(&q, |s| !s.active()).cached, 70);
        q.shutdown();
    }
    #[test]
    fn foreground_requests_defer_background_and_stale_files_are_not_cached_hits() {
        let f = Fixture::new();
        let foreground = Arc::new(AtomicUsize::new(1));
        let q = f.queue(foreground.clone());
        q.start().unwrap();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(q.status().processed, 0);
        fs::write(f.root.join("photo-0.jpg"), [1, 2, 3]).unwrap();
        foreground.store(0, Ordering::Release);
        let s = wait(&q, |s| !s.active());
        assert_eq!(s.status, "partial");
        assert_eq!((s.cached, s.errors), (69, 1));
        assert_eq!(s.processed, 70);
        q.shutdown();
    }
    #[test]
    fn interrupted_job_and_missing_assets_are_explicit_and_invalid_models_fail_once() {
        let f = Fixture::new();
        let connection = queue_db(&f.data).unwrap();
        persist(
            &connection,
            &Status {
                status: "running".into(),
                processed: 9,
                ..Default::default()
            },
        )
        .unwrap();
        drop(connection);
        let q = f.queue(Arc::new(AtomicUsize::new(0)));
        assert_eq!(q.status().status, "interrupted");
        assert_eq!(q.status().processed, 9);
        fs::remove_file(f.assets.directory.join("onnxruntime.dll")).unwrap();
        assert!(q.start().is_err());
        assert!(!q.assets().available);
        fs::write(f.assets.directory.join("onnxruntime.dll"), [1]).unwrap();
        fs::remove_file(f.data.join("faces.sqlite")).unwrap();
        q.start().unwrap();
        let s = wait(&q, |s| !s.active());
        assert_eq!(s.status, "failed");
        assert_eq!(s.errors, 1);
        assert_eq!(s.analyzed, 0);
        q.shutdown();
    }
    #[test]
    fn atomic_store_guard_rejects_a_catalog_revision_changed_after_analysis() {
        let f = Fixture::new();
        let photo = catalog::list_photos(
            &f.database,
            &GalleryQuery {
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .items
        .remove(0);
        let mut store = FaceStore::open(&f.data.join("faces.sqlite")).unwrap();
        let analysis = store.load(&photo, PIPELINE_KEY).unwrap().unwrap();
        Connection::open(&f.database)
            .unwrap()
            .execute(
                "UPDATE photos SET content_revision=content_revision+1 WHERE id=?1",
                [photo.id],
            )
            .unwrap();
        assert!(store
            .save_current(&f.database, &photo, PIPELINE_KEY, &analysis)
            .is_err());
        assert!(store.load(&photo, PIPELINE_KEY).unwrap().is_some());
    }
}
