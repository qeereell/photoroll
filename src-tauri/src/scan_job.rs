use photobase_core::{catalog, scan_folder, Result, ScanControl};
use photobase_faces::queue::Queue;
use rusqlite::Connection;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Default, Serialize)]
pub struct RootStatus {
    pub id: i64,
    pub total: u64,
    pub processed: u64,
    pub errors: u64,
}
#[derive(Clone, Default, Serialize)]
pub struct Status {
    pub id: u64,
    pub mode: String,
    pub stage: String,
    pub status: String,
    pub total: u64,
    pub processed: u64,
    pub cached: u64,
    pub errors: u64,
    pub media_errors: u64,
    pub face_errors: u64,
    pub video_total: u64,
    pub video_processed: u64,
    pub video_errors: u64,
    pub analyzed: u64,
    pub faces: u64,
    pub elapsed_ms: u64,
    pub issues: Vec<String>,
    pub roots: Vec<RootStatus>,
}
impl Status {
    pub fn active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "starting" | "running" | "paused" | "cancelling"
        )
    }
}
pub struct Job {
    status: Arc<Mutex<Status>>,
    control: Mutex<Arc<ScanControl>>,
    cancelled: Arc<AtomicBool>,
    sequence: AtomicU64,
    gate: Mutex<()>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(Status::default())),
            control: Mutex::new(Arc::new(ScanControl::default())),
            cancelled: Arc::new(AtomicBool::new(false)),
            sequence: AtomicU64::new(0),
            gate: Mutex::new(()),
            worker: Mutex::new(None),
        }
    }
}
impl Job {
    pub fn shutdown(&self, faces: &Queue) {
        let _ = self.control("cancel", faces);
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
    pub fn reset(&self, faces: &Queue) {
        let _ = self.control("cancel", faces);
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
        let _gate = self.gate.lock().unwrap();
        self.cancelled.store(false, Ordering::Release);
        *self.control.lock().unwrap() = Arc::new(ScanControl::default());
        *self.status.lock().unwrap() = Status::default();
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn lock_idle(&self) -> Result<MutexGuard<'_, ()>> {
        let gate = self.gate.try_lock().map_err(|_| "Сканирование занято. Повторите попытку.")?;
        if self.status().active() {
            return Err("Дождитесь окончания сканирования медиатеки.".into());
        }
        Ok(gate)
    }
    pub fn start_legacy_faces(&self, faces: &Queue) -> Result<photobase_faces::queue::Status> {
        let _gate = self.gate.lock().unwrap();
        if self.status().active() {
            return Err("Сканирование уже выполняется".into());
        }
        faces.start()
    }
    pub fn control(&self, action: &str, faces: &Queue) -> Result<Status> {
        self.control_for(action, None, faces)
    }
    pub fn control_for(&self, action: &str, id: Option<u64>, faces: &Queue) -> Result<Status> {
        let _gate = self.gate.lock().unwrap();
        let mut status = self.status.lock().unwrap();
        if !matches!(action, "pause" | "resume" | "cancel") {
            return Err("Неизвестное действие".into());
        }
        if id.is_some_and(|id| id != status.id) {
            return Err("Задание уже сменилось".into());
        }
        if !status.active() {
            return Ok(status.clone());
        }
        let control = self.control.lock().unwrap();
        match action {
            "pause" => {
                control.pause();
                status.status = "paused".into();
            }
            "resume" => {
                control.resume();
                status.status = "running".into();
            }
            _ => {
                self.cancelled.store(true, Ordering::Release);
                control.cancel();
                status.status = "cancelling".into();
            }
        }
        if status.stage == "faces" {
            faces.control(action)?;
        }
        Ok(status.clone())
    }
    pub fn start(
        &self,
        database: PathBuf,
        cache: PathBuf,
        paths: Vec<String>,
        mode: String,
        use_cache: bool,
        faces: Arc<Queue>,
        on_catalog_updated: impl Fn(u64) + Send + 'static,
    ) -> Result<Status> {
        let _gate = self.gate.try_lock()
            .map_err(|_| "Дождитесь окончания операции с каталогом.")?;
        if self.status().active() || faces.status().active() {
            return Err("Сканирование уже выполняется".into());
        }
        if paths.is_empty() || !matches!(mode.as_str(), "thumbs" | "full" | "faces" | "discover") {
            return Err("Выберите папки и режим сканирования".into());
        }
        if matches!(mode.as_str(), "full" | "faces") && !faces.assets().available {
            return Err("Компоненты анализа лиц отсутствуют".into());
        }
        let paths = paths
            .into_iter()
            .map(|p| std::fs::canonicalize(p).map(|p| p.to_string_lossy().into_owned()))
            .collect::<std::io::Result<Vec<_>>>()?;
        if let Some(previous) = self.worker.lock().unwrap().take() {
            let _ = previous.join();
        }
        let control = Arc::new(ScanControl::default());
        *self.control.lock().unwrap() = control.clone();
        self.cancelled.store(false, Ordering::Release);
        *self.status.lock().unwrap() = Status {
            id: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
            mode: mode.clone(),
            stage: "discover".into(),
            status: "starting".into(),
            ..Default::default()
        };
        let initial = self.status();
        let job_id = initial.id;
        let status = self.status.clone();
        let cancelled = self.cancelled.clone();
        let worker = std::thread::spawn(move || {
            let started = Instant::now();
            let run = || -> Result<()> {
                for path in &paths {
                    if !control.checkpoint() {
                        return Ok(());
                    }
                    let report = scan_folder(&PathBuf::from(path), &database, &control, |_| {})?;
                    // This root's discovery transactions are committed. Let the
                    // gallery request current revisions while media work continues.
                    on_catalog_updated(job_id);
                    let mut s = status.lock().unwrap();
                    s.errors += report.errors;
                    for issue in report.issues.into_iter().take(5) {
                        if s.issues.len() == 5 {
                            s.issues.remove(0);
                        }
                        s.issues
                            .push(format!("{}: {}", issue.path.display(), issue.message));
                    }
                    if report.status == "cancelled" {
                        return Ok(());
                    }
                }
                if !control.checkpoint() {
                    return Ok(());
                }
                let connection =
                    Connection::open(cache.parent().unwrap().join("media-queue.sqlite"))?;
                connection.busy_timeout(Duration::from_secs(5))?;
                connection.pragma_update(None, "journal_mode", "WAL")?;
                // This queue contains only disposable progress, rebuilt at every start.
                // NORMAL avoids an fsync per cache hit. Catalog metadata/preferences
                // are written on their own connections with their existing durability.
                connection.pragma_update(None, "synchronous", "NORMAL")?;
                connection.execute(
                    "ATTACH DATABASE ?1 AS catalog",
                    [database.to_string_lossy().as_ref()],
                )?;
                connection.execute_batch("CREATE TEMP TABLE selected(id INTEGER PRIMARY KEY);
                    CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY,done INTEGER NOT NULL DEFAULT 0,error INTEGER NOT NULL DEFAULT 0);
                    DELETE FROM items;")?;
                let roots = catalog::list_roots(&database)?;
                let ids: Vec<i64> = roots
                    .iter()
                    .filter(|r| paths.iter().any(|p| std::path::Path::new(p) == r.path))
                    .map(|r| r.id)
                    .collect();
                if ids.is_empty() {
                    return Err("Выбранные папки не найдены".into());
                }
                for id in &ids {
                    connection.execute("INSERT INTO selected VALUES(?1)", [id])?;
                }
                if mode != "faces" {
                    let mut cursor = 0;
                    {
                        let mut s = status.lock().unwrap();
                        s.stage = "videos".into();
                        s.video_total=connection.query_row("SELECT count(*) FROM catalog.videos v WHERE (?1 OR v.metadata_state='pending' OR json_extract(v.details,'$.poster_issue') IS NOT NULL) AND EXISTS(SELECT 1 FROM catalog.video_roots r JOIN selected s ON s.id=r.root_id WHERE r.video_id=v.id AND r.available=1)",[!use_cache],|r|r.get::<_,i64>(0))? as u64;
                    }
                    loop {
                        if !control.checkpoint() {
                            return Ok(());
                        }
                        let page = photobase_core::videos::pending(&database, &ids, cursor, !use_cache)?;
                        if page.is_empty() {
                            break;
                        }
                        for video in page {
                            if !control.checkpoint() {
                                return Ok(());
                            }
                            let result = crate::videos::prepare(&database, &cache, &video);
                            let issue = match result {
                                Ok(d) => d.issue.or(d.poster_issue),
                                Err(e) => Some(e.to_string()),
                            };
                            let mut s = status.lock().unwrap();
                            s.video_processed += 1;
                            s.elapsed_ms = started.elapsed().as_millis() as u64;
                            if let Some(issue) = issue {
                                s.video_errors += 1;
                                s.errors += 1;
                                if s.issues.len() == 5 {
                                    s.issues.remove(0);
                                }
                                s.issues
                                    .push(format!("Видео {}: {issue}", video.path.display()));
                            }
                            cursor = video.id;
                        }
                    }
                }
                connection.execute_batch("INSERT INTO items(id) SELECT p.id FROM catalog.photos p
                    WHERE EXISTS(SELECT 1 FROM catalog.root_files r JOIN selected s ON s.id=r.root_id WHERE r.photo_id=p.id AND r.available=1);")?;
                let total: i64 =
                    connection.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
                {
                    let mut s = status.lock().unwrap();
                    s.total = total as u64;
                    s.roots = ids.iter().map(|id| Ok(RootStatus {id:*id,
                        total:connection.query_row("SELECT COUNT(*) FROM items i JOIN catalog.root_files r ON r.photo_id=i.id WHERE r.root_id=?1 AND r.available=1", [id], |r| r.get::<_, i64>(0))? as u64,
                        ..Default::default()})).collect::<Result<Vec<_>>>()?;
                    s.stage = if mode == "faces" {
                        "faces"
                    } else if mode == "discover" {
                        "discover"
                    } else {
                        "media"
                    }
                    .into();
                    if mode == "discover" {
                        s.processed = s.total;
                        for r in &mut s.roots {
                            r.processed = r.total;
                        }
                    }
                    if s.status != "paused" && s.status != "cancelling" {
                        s.status = "running".into();
                    }
                }
                if mode != "faces" && mode != "discover" {
                    let mut cursor = 0i64;
                    loop {
                        if !control.checkpoint() {
                            return Ok(());
                        }
                        let mut stmt = connection
                            .prepare("SELECT id FROM items WHERE id>?1 ORDER BY id LIMIT 32")?;
                        let page = stmt
                            .query_map([cursor], |r| r.get::<_, i64>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        if page.is_empty() {
                            break;
                        }
                        for id in page {
                            if !control.checkpoint() {
                                return Ok(());
                            }
                            // Force regeneration uses a separate output directory then atomically publishes
                            // through the same media writer. Existing foreground cache remains safe.
                            let result = if use_cache {
                                photobase_media::preview(&database, &cache, id, 512)
                            } else {
                                photobase_media::refresh_preview(&database, &cache, id, 512)
                            };
                            let failed = result.is_err();
                            connection.execute(
                                "UPDATE items SET done=1,error=?2 WHERE id=?1",
                                rusqlite::params![id, failed],
                            )?;
                            let memberships = {
                                let mut stmt=connection.prepare("SELECT root_id FROM catalog.root_files WHERE photo_id=?1 AND available=1")?;
                                let rows = stmt
                                    .query_map([id], |r| r.get::<_, i64>(0))?
                                    .collect::<rusqlite::Result<Vec<_>>>()?;
                                rows
                            };
                            let mut s = status.lock().unwrap();
                            s.processed += 1;
                            s.elapsed_ms = started.elapsed().as_millis() as u64;
                            match result {
                                Ok(p) => {
                                    if p.cache_hit {
                                        s.cached += 1;
                                    }
                                }
                                Err(e) => {
                                    s.errors += 1;
                                    if s.issues.len() == 5 {
                                        s.issues.remove(0);
                                    }
                                    s.issues.push(format!("Фото {id}: {e}"));
                                }
                            }
                            for root in &mut s.roots {
                                if memberships.contains(&root.id) {
                                    root.processed += 1;
                                    if failed {
                                        root.errors += 1;
                                    }
                                }
                            }
                            cursor = id;
                            drop(s);
                            std::thread::yield_now();
                        }
                    }
                }
                {
                    let mut s = status.lock().unwrap();
                    s.media_errors = s.errors;
                }
                if mode == "faces" || mode == "full" {
                    if !control.checkpoint() {
                        return Ok(());
                    }
                    // Serialize transition and controls through the status lock. A cancelled/paused
                    // media stage can never accidentally start the next stage.
                    {
                        let mut s = status.lock().unwrap();
                        if cancelled.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        faces.start_selected(ids, use_cache)?;
                        s.stage = "faces".into();
                        s.processed = 0;
                        s.cached = 0;
                        if s.status == "paused" {
                            faces.control("pause")?;
                        }
                    }
                    loop {
                        let p = faces.status();
                        {
                            let mut s = status.lock().unwrap();
                            s.total = p.total;
                            s.processed = p.processed;
                            s.cached = p.cached;
                            s.face_errors = p.errors;
                            s.analyzed = p.analyzed;
                            s.faces = p.faces;
                            s.errors = s.media_errors + p.errors;
                            s.roots = p
                                .roots
                                .iter()
                                .map(|r| RootStatus {
                                    id: r.id,
                                    total: r.total,
                                    processed: r.processed,
                                    errors: r.errors,
                                })
                                .collect();
                            s.elapsed_ms = started.elapsed().as_millis() as u64;
                            if !p.active() {
                                s.issues.extend(p.issues.clone());
                                if p.status == "failed" {
                                    return Err("Не удалось выполнить анализ лиц".into());
                                }
                                if p.status == "cancelled" {
                                    cancelled.store(true, Ordering::Release);
                                }
                            }
                        }
                        if !p.active() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(80));
                    }
                }
                Ok(())
            };
            let result = run();
            let mut s = status.lock().unwrap();
            s.elapsed_ms = started.elapsed().as_millis() as u64;
            s.status = if cancelled.load(Ordering::Acquire) {
                "cancelled"
            } else if result.is_err() {
                "failed"
            } else if s.errors > 0 {
                "partial"
            } else {
                "completed"
            }
            .into();
            if let Err(e) = result {
                s.issues.push(e.to_string());
            }
        });
        *self.worker.lock().unwrap() = Some(worker);
        Ok(initial)
    }
}
