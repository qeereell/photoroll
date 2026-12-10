use photobase_core::{catalog, objects, scan_folder, Result, ScanControl};
use photobase_faces::queue::Queue;
use rusqlite::Connection;
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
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
        foreground: Arc<AtomicUsize>,
        on_catalog_updated: impl Fn(u64) + Send + 'static,
    ) -> Result<Status> {
        let _gate = self.gate.try_lock()
            .map_err(|_| "Дождитесь окончания операции с каталогом.")?;
        if self.status().active() || faces.status().active() {
            return Err("Сканирование уже выполняется".into());
        }
        if paths.is_empty() || !matches!(mode.as_str(), "thumbs" | "full" | "faces" | "discover" | "objects") {
            return Err("Выберите папки и режим сканирования".into());
        }
        if matches!(mode.as_str(), "full" | "faces") && !faces.assets().available {
            return Err("Компоненты анализа лиц отсутствуют".into());
        }
        let mut paths = paths
            .into_iter()
            .map(|p| std::fs::canonicalize(p).map(|p| p.to_string_lossy().into_owned()))
            .collect::<std::io::Result<Vec<_>>>()?;
        let objects_runtime = if mode == "objects" {
            paths.sort_unstable();
            paths.dedup();
            let catalog = Connection::open(&database)?;
            catalog.busy_timeout(Duration::from_secs(3))?;
            let mut connected = catalog.prepare("SELECT EXISTS(SELECT 1 FROM roots WHERE path=?1)")?;
            for path in &paths {
                if !connected.query_row([path], |row| row.get::<_, bool>(0))? {
                    return Err("Для анализа объектов выберите подключённые папки".into());
                }
            }
            let runtime = faces.assets().directory.join("onnxruntime.dll");
            if !runtime.is_file() {
                return Err("Для анализа объектов нужна библиотека ONNX Runtime из папки face-assets".into());
            }
            Some(runtime)
        } else {
            None
        };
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
                if mode != "faces" && mode != "objects" {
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
                    } else if mode == "objects" {
                        "objects"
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
                    let mut analyzer = None;
                    let mut cursor = 0i64;
                    let item_query = if objects_runtime.is_some() {
                        format!("SELECT i.id, p.content_revision,
                           EXISTS(SELECT 1 FROM catalog.photo_objects o WHERE o.photo_id=i.id
                             AND o.revision=p.content_revision AND o.pipeline={})
                         FROM items i JOIN catalog.photos p ON p.id=i.id
                         WHERE i.id>?1 ORDER BY i.id LIMIT 32", objects::PIPELINE)
                    } else {
                        "SELECT id, 0, 0 FROM items WHERE id>?1 ORDER BY id LIMIT 32".into()
                    };
                    let mut items = connection.prepare(&item_query)?;
                    let mut mark_done =
                        connection.prepare("UPDATE items SET done=1,error=?2 WHERE id=?1")?;
                    let mut memberships = connection.prepare(
                        "SELECT r.root_id FROM catalog.root_files r JOIN selected s ON s.id=r.root_id
                         WHERE r.photo_id=?1 AND r.available=1"
                    )?;
                    let mut record = |id, result: Result<bool>| -> Result<()> {
                        let failed = result.is_err();
                        if objects_runtime.is_none() {
                            mark_done.execute(rusqlite::params![id, failed])?;
                        }
                        let selected_memberships = memberships
                            .query_map([id], |r| r.get::<_, i64>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        let mut s = status.lock().unwrap();
                        s.processed += 1;
                        s.elapsed_ms = started.elapsed().as_millis() as u64;
                        match result {
                            Ok(true) => s.cached += 1,
                            Ok(false) if mode == "objects" => s.analyzed += 1,
                            Ok(false) => {}
                            Err(e) => {
                                s.errors += 1;
                                if s.issues.len() == 5 {
                                    s.issues.remove(0);
                                }
                                s.issues.push(format!("Фото {id}: {e}"));
                            }
                        }
                        for root in &mut s.roots {
                            if selected_memberships.contains(&root.id) {
                                root.processed += 1;
                                if failed {
                                    root.errors += 1;
                                }
                            }
                        }
                        Ok(())
                    };
                    let thumbnails = ThumbnailBatch {
                        database: &database,
                        cache: &cache,
                        control: &control,
                        foreground: &foreground,
                        use_cache,
                        workers: std::thread::available_parallelism()
                            .map_or(1, |cpus| (cpus.get() / 4).clamp(1, 3)),
                    };
                    loop {
                        if !control.checkpoint() {
                            return Ok(());
                        }
                        let page = items
                            .query_map([cursor], |r| {
                                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?))
                            })?
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        if page.is_empty() {
                            break;
                        }
                        cursor = page.last().unwrap().0;
                        let Some(runtime) = &objects_runtime else {
                            let ids = page.iter().map(|&(id, _, _)| id).collect::<Vec<_>>();
                            if !thumbnails.process(&ids, &mut record)? {
                                return Ok(());
                            }
                            continue;
                        };
                        for (id, revision, indexed) in page {
                            if !control.checkpoint() {
                                return Ok(());
                            }
                            let mut timing = photobase_media::profile::Timer::analysis(id, "objects");
                            let result = if use_cache && indexed {
                                Ok(true)
                            } else {
                                if analyzer.is_none() {
                                    timing.begin("model_load");
                                    analyzer = Some(crate::objects::Analyzer::load(runtime)
                                        .map_err(|e| format!("Не удалось загрузить модель объектов: {e}"))?);
                                }
                                timing.begin("preview");
                                let classified = photobase_media::preview(&database, &cache, id, 512)
                                    .and_then(|preview| analyzer.as_mut().unwrap().classify(&preview.path, &mut timing));
                                match classified {
                                    Ok(labels) => {
                                        timing.begin("write");
                                        let saved = connection.execute(
                                            "INSERT INTO catalog.photo_objects(photo_id,revision,pipeline,labels)
                                             SELECT id,content_revision,?3,?4 FROM catalog.photos
                                             WHERE id=?1 AND content_revision=?2
                                             ON CONFLICT(photo_id) DO UPDATE SET revision=excluded.revision,
                                                 pipeline=excluded.pipeline,labels=excluded.labels",
                                            rusqlite::params![id, revision, objects::PIPELINE, labels]
                                        )?;
                                        if saved == 0 {
                                            Err("Версия файла изменилась во время анализа".into())
                                        } else {
                                            Ok(false)
                                        }
                                    }
                                    Err(error) => Err(error),
                                }
                            };
                            if let Ok(cached) = result.as_ref() {
                                timing.success(*cached);
                            }
                            timing.begin("progress");
                            record(id, result)?;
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

struct ThumbnailBatch<'a> {
    database: &'a Path,
    cache: &'a Path,
    control: &'a ScanControl,
    foreground: &'a AtomicUsize,
    use_cache: bool,
    workers: usize,
}

impl ThumbnailBatch<'_> {
    fn ready(&self) -> bool {
        while self.control.checkpoint() {
            if self.foreground.load(Ordering::Acquire) == 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    fn process(
        &self,
        ids: &[i64],
        record: &mut impl FnMut(i64, Result<bool>) -> Result<()>,
    ) -> Result<bool> {
        let workers = self.workers.min(ids.len());
        std::thread::scope(|scope| {
            // Each worker can hold only one JPEG pending publication. Round-robin
            // receives preserve catalog order while workers decode the next images.
            let receivers = (0..workers)
                .map(|start| {
                    let (send, receive) = mpsc::sync_channel(0);
                    scope.spawn(move || {
                        for &id in ids.iter().skip(start).step_by(workers) {
                            if !self.ready() {
                                break;
                            }
                            let prepared = photobase_media::prepare_thumbnail(
                                self.database,
                                self.cache,
                                id,
                                self.use_cache,
                            );
                            if send.send(prepared).is_err() {
                                break;
                            }
                        }
                    });
                    receive
                })
                .collect::<Vec<_>>();
            for (index, &id) in ids.iter().enumerate() {
                if !self.control.checkpoint() {
                    return Ok(false);
                }
                let Ok(prepared) = receivers[index % workers].recv() else {
                    return Ok(false);
                };
                if !self.control.checkpoint() {
                    return Ok(false);
                }
                let result = prepared
                    .and_then(|thumbnail| thumbnail.publish(self.database, self.cache));
                if let Err(error) = record(id, result) {
                    self.control.cancel();
                    return Err(error);
                }
            }
            Ok(true)
        })
    }
}
