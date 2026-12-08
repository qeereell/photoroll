//! Local, metadata-only discovery. Photo contents are never opened or changed.
//! A candidate extension does not imply successful image decoding or face analysis.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::error::Error;
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod catalog;
mod catalog_trace;
pub mod albums;
pub mod events;
pub mod pins;
pub mod portraits;
mod gallery_schema;
pub mod geography;
pub mod screenshots;
pub mod smart_folders;
pub mod stacks;
pub mod videos;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const BATCH_SIZE: u64 = 512;
const MAX_REPORTED_ISSUES: usize = 32;

#[derive(Clone, Copy, Default)]
struct ControlState {
    paused: bool,
    cancelled: bool,
}

/// Cooperative control; cancellation also wakes a paused scan.
#[derive(Default)]
pub struct ScanControl {
    state: Mutex<ControlState>,
    changed: Condvar,
}

impl ScanControl {
    pub fn pause(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).paused = true;
    }

    pub fn resume(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).paused = false;
        self.changed.notify_all();
    }

    pub fn cancel(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancelled = true;
        self.changed.notify_all();
    }

    pub fn checkpoint(&self) -> bool {
        self.checkpoint_with_pause_hook(|| {})
    }

    pub fn checkpoint_with_pause_hook<F: FnMut()>(&self, mut on_pause: F) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.paused && !state.cancelled {
            drop(state);
            on_pause();
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.paused && !state.cancelled {
                state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            !state.cancelled
        } else {
            !state.cancelled
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ScanIssue {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub schema_version: u32,
    pub root: PathBuf,
    pub database: PathBuf,
    pub scan_id: i64,
    pub status: String,
    pub directories: u64,
    pub entries: u64,
    pub candidates: u64,
    pub added: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub missing_memberships: u64,
    pub skipped_links: u64,
    pub candidate_bytes: u64,
    pub errors: u64,
    pub elapsed_ms: u64,
    pub issues: Vec<ScanIssue>,
}

impl ScanReport {
    fn issue(&mut self, path: &Path, error: impl std::fmt::Display) {
        self.errors += 1;
        if self.issues.len() < MAX_REPORTED_ISSUES {
            self.issues.push(ScanIssue {
                path: path.to_owned(),
                message: error.to_string(),
            });
        }
    }
}

fn timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn modified_key(metadata: &Metadata) -> std::io::Result<String> {
    let modified = metadata.modified()?;
    Ok(match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos().to_string(),
        Err(error) => format!("-{}", error.duration().as_nanos()),
    })
}

fn is_reparse_point(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn is_candidate(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "heic"
                    | "heif"
                    | "avif"
                    | "tif"
                    | "tiff"
                    | "bmp"
                    | "gif"
                    | "dng"
                    | "cr2"
                    | "cr3"
                    | "nef"
                    | "nrw"
                    | "arw"
                    | "raf"
                    | "rw2"
                    | "orf"
                    | "pef"
            )
        })
        .unwrap_or(false)
}

fn initialize(connection: &Connection) -> Result<()> {
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    // Keep SQLite's durable default; throughput does not justify unsafe writes.
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 4 {
        return Err(
            format!("Catalog schema {version} is newer than this application supports").into(),
        );
    }
    videos::initialize(connection)?;
    portraits::migrate(connection)?;
    if version == 4 {
        return catalog::places::migrate(connection);
    }
    if version == 3 {
        if let Some(path) = connection.path() {
            let backup = Path::new(path).with_file_name("catalog.sqlite.before-stacks-v3.sqlite");
            if !backup.exists() {
                connection.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
            }
        }
        stacks::migrate(connection)?;
        return catalog::places::migrate(connection);
    }
    if version == 2 {
        // Snapshot includes committed WAL pages. Never overwrite an earlier copy.
        if let Some(path) = connection.path() {
            let backup = Path::new(path).with_file_name("catalog.sqlite.before-gallery-v2.sqlite");
            if !backup.exists() {
                connection.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
            }
        }
        gallery_schema::migrate(connection)?;
        stacks::migrate(connection)?;
        return catalog::places::migrate(connection);
    }
    connection.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS roots (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE
         );
         CREATE TABLE IF NOT EXISTS scans (
             id INTEGER PRIMARY KEY,
             root_id INTEGER NOT NULL REFERENCES roots(id),
             started_ms INTEGER NOT NULL,
             finished_ms INTEGER,
             status TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS photos (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE,
             size_bytes INTEGER NOT NULL,
             modified_ns TEXT NOT NULL,
             content_revision INTEGER NOT NULL DEFAULT 1,
             metadata_state TEXT NOT NULL DEFAULT 'pending'
         );
         CREATE TABLE IF NOT EXISTS root_files (
             root_id INTEGER NOT NULL REFERENCES roots(id),
             photo_id INTEGER NOT NULL REFERENCES photos(id),
             seen_scan_id INTEGER NOT NULL REFERENCES scans(id),
             available INTEGER NOT NULL DEFAULT 1,
             PRIMARY KEY(root_id, photo_id)
         );
         CREATE INDEX IF NOT EXISTS root_files_photo ON root_files(photo_id);
         CREATE INDEX IF NOT EXISTS root_files_cover ON root_files(photo_id, available, root_id);
         CREATE TABLE IF NOT EXISTS photo_preferences (
             photo_id INTEGER PRIMARY KEY REFERENCES photos(id),
             favorite INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS photo_details (
             photo_id INTEGER PRIMARY KEY REFERENCES photos(id),
             content_revision INTEGER NOT NULL,
             width INTEGER NOT NULL, height INTEGER NOT NULL,
             taken_at TEXT, make TEXT, model TEXT,
             latitude REAL, longitude REAL,
             orientation INTEGER NOT NULL DEFAULT 1
         );
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS photos_modified ON photos(CAST(modified_ns AS INTEGER), id);
         PRAGMA user_version = 2;
         COMMIT;",
    )?;
    gallery_schema::migrate(connection)?;
    stacks::migrate(connection)?;
    screenshots::migrate(connection)?;
    catalog::places::migrate(connection)
}

fn record_file(
    connection: &Connection,
    root_id: i64,
    report: &mut ScanReport,
    path: &Path,
    metadata: &Metadata,
    trace: &mut catalog_trace::CatalogTrace,
) -> Result<()> {
    if videos::is_video(path) {
        return videos::record(connection, root_id, report, path, metadata);
    }
    let Some(path_text) = path.to_str() else {
        report.issue(
            path,
            "Path cannot be represented as Unicode; skipped without lossy conversion",
        );
        return Ok(());
    };
    let modified = match modified_key(metadata) {
        Ok(modified) => modified,
        Err(error) => {
            report.issue(path, error);
            return Ok(());
        }
    };
    let size = i64::try_from(metadata.len())?;
    let read = trace.now();
    let existing: Option<(i64, i64, String)> = connection
        .prepare_cached("SELECT id, size_bytes, modified_ns FROM photos WHERE path = ?1")?
        .query_row([path_text], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    trace.record("read-photo", read);
    let write = trace.now();
    let photo_id = match existing {
        Some((id, old_size, old_modified)) => {
            if size == old_size && modified == old_modified {
                report.unchanged += 1;
            } else {
                connection.prepare_cached(
                    "UPDATE photos SET size_bytes = ?1, modified_ns = ?2,
                     content_revision = content_revision + 1, metadata_state = 'pending' WHERE id = ?3",
                )?.execute(params![size, modified, id])?;
                report.changed += 1;
            }
            id
        }
        None => {
            connection
                .prepare_cached(
                    "INSERT INTO photos(path, size_bytes, modified_ns) VALUES (?1, ?2, ?3)",
                )?
                .execute(params![path_text, size, modified])?;
            report.added += 1;
            connection.last_insert_rowid()
        }
    };
    connection.prepare_cached(
        "INSERT INTO root_files(root_id, photo_id, seen_scan_id, available) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT(root_id, photo_id) DO UPDATE SET seen_scan_id = excluded.seen_scan_id, available = 1",
    )?.execute(params![root_id, photo_id, report.scan_id])?;
    trace.record("write-photo", write);
    report.candidate_bytes += metadata.len();
    Ok(())
}

/// Scan one explicitly selected directory. Source files are not opened.
/// Database, lock and WAL files must be outside that directory.
/// Changes are detected by (size, modification time), not by content verification.
pub fn scan_folder(
    root: &Path,
    database: &Path,
    control: &ScanControl,
    mut on_progress: impl FnMut(&ScanReport),
) -> Result<ScanReport> {
    let mut trace = catalog_trace::CatalogTrace::new("scan");
    let preparation = trace.now();
    let started = Instant::now();
    let root = fs::canonicalize(root)?;
    if !root.is_dir() {
        return Err("The scan root must be a directory".into());
    }
    if root.to_str().is_none() {
        return Err("Root path cannot be represented as Unicode".into());
    }
    let absolute_database = std::path::absolute(database)?;
    // Resolve the nearest existing ancestor before creating any catalog directory.
    let mut ancestor = absolute_database.parent().ok_or("Database has no parent")?;
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .ok_or("Database has no existing ancestor")?;
    }
    if fs::canonicalize(ancestor)?.starts_with(&root) {
        return Err("Store the catalog outside the source photo directory".into());
    }
    fs::create_dir_all(absolute_database.parent().ok_or("Database has no parent")?)?;
    let database = fs::canonicalize(absolute_database.parent().unwrap())?.join(
        absolute_database
            .file_name()
            .ok_or("Database has no filename")?,
    );
    if database.starts_with(&root) {
        return Err("Store the catalog outside the source photo directory".into());
    }
    if database.exists() {
        let existing = fs::symlink_metadata(&database)?;
        if is_reparse_point(&existing) || existing.file_type().is_symlink() {
            return Err("Catalog path must not be a symbolic link or reparse point".into());
        }
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(database.with_extension("scan.lock"))?;
    lock.try_lock()
        .map_err(|error| format!("Another scan is using this catalog: {error}"))?;
    trace.record("prepare", preparation);
    let mut connection = trace.time("open", || Connection::open(&database))?;
    connection.busy_timeout(Duration::from_secs(5))?;
    trace.time("initialize", || initialize(&connection))?;
    trace.time("register-root", || connection.execute(
        "INSERT OR IGNORE INTO roots(path) VALUES (?1)",
        [root.to_str().unwrap()],
    ))?;
    let root_id: i64 = trace.time("read-root", || connection.query_row(
        "SELECT id FROM roots WHERE path = ?1",
        [root.to_str().unwrap()],
        |row| row.get(0),
    ))?;
    // Holding the catalog lock proves that older running scans have no live writer.
    trace.time("recover-scans", || connection.execute(
        "UPDATE scans SET status = 'interrupted', finished_ms = ?1 WHERE status = 'running'",
        [timestamp_ms()],
    ))?;
    trace.time("register-scan", || connection.execute(
        "INSERT INTO scans(root_id, started_ms, status) VALUES (?1, ?2, 'running')",
        params![root_id, timestamp_ms()],
    ))?;
    let mut report = ScanReport {
        schema_version: 1,
        root,
        database,
        scan_id: connection.last_insert_rowid(),
        status: "running".into(),
        directories: 0,
        entries: 0,
        candidates: 0,
        added: 0,
        changed: 0,
        unchanged: 0,
        missing_memberships: 0,
        skipped_links: 0,
        candidate_bytes: 0,
        errors: 0,
        elapsed_ms: 0,
        issues: Vec::new(),
    };
    on_progress(&report);
    let result = walk(
        &mut connection,
        root_id,
        &mut report,
        control,
        started,
        &mut on_progress,
        &mut trace,
    );
    if let Err(error) = result {
        let _ = connection.execute_batch("ROLLBACK");
        let _ = connection.execute(
            "UPDATE scans SET status = 'failed', finished_ms = ?1 WHERE id = ?2",
            params![timestamp_ms(), report.scan_id],
        );
        return Err(error);
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    on_progress(&report);
    Ok(report)
}

fn walk(
    connection: &mut Connection,
    root_id: i64,
    report: &mut ScanReport,
    control: &ScanControl,
    started: Instant,
    on_progress: &mut impl FnMut(&ScanReport),
    trace: &mut catalog_trace::CatalogTrace,
) -> Result<()> {
    let mut in_transaction = false;
    let mut pending = vec![report.root.clone()];
    let mut last_progress = Instant::now();
    let mut since_commit: u64 = 0;
    let mut cancelled = false;

    let checkpoint = |conn: &Connection, in_tx: &mut bool, sc: &mut u64, trace: &mut catalog_trace::CatalogTrace| -> Result<bool> {
        let mut pause_err = None;
        let continue_scan = control.checkpoint_with_pause_hook(|| {
            if *in_tx {
                if let Err(e) = trace.time("commit-pause", || conn.execute_batch("COMMIT")) {
                    pause_err = Some(e);
                }
                *in_tx = false;
                *sc = 0;
            }
        });
        if let Some(err) = pause_err {
            return Err(err.into());
        }
        Ok(continue_scan)
    };

    let walk = trace.now();
    'directories: while let Some(directory) = pending.pop() {
        if !checkpoint(connection, &mut in_transaction, &mut since_commit, trace)? {
            cancelled = true;
            break;
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                report.issue(&directory, error);
                continue;
            }
        };
        report.directories += 1;
        for entry in entries {
            if !checkpoint(connection, &mut in_transaction, &mut since_commit, trace)? {
                cancelled = true;
                break 'directories;
            }
            if last_progress.elapsed() >= Duration::from_millis(200) {
                report.elapsed_ms = started.elapsed().as_millis() as u64;
                on_progress(report);
                last_progress = Instant::now();
            }
            report.entries += 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.issue(&directory, error);
                    continue;
                }
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    report.issue(&path, error);
                    continue;
                }
            };
            if file_type.is_symlink() {
                report.skipped_links += 1;
                continue;
            }
            if file_type.is_dir() {
                match entry.metadata() {
                    Ok(metadata) if is_reparse_point(&metadata) => report.skipped_links += 1,
                    Ok(_) => pending.push(path),
                    Err(error) => report.issue(&path, error),
                }
                continue;
            }
            if !file_type.is_file() || (!is_candidate(&path) && !videos::is_video(&path)) {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) => {
                    report.issue(&path, error);
                    continue;
                }
            };
            if is_reparse_point(&metadata) {
                report.skipped_links += 1;
                continue;
            }
            report.candidates += 1;
            if !in_transaction {
                // Reserve the writer before record_file reads the current
                // revision. A concurrent metadata commit can otherwise
                // invalidate that read snapshot before the first write.
                trace.time("writer", || connection.execute_batch("BEGIN IMMEDIATE"))?;
                in_transaction = true;
            }
            record_file(connection, root_id, report, &path, &metadata, trace)?;
            since_commit += 1;
            if since_commit >= BATCH_SIZE {
                trace.time("commit-catalog", || connection.execute_batch("COMMIT"))?;
                in_transaction = false;
                since_commit = 0;
            }
        }
    }
    if in_transaction {
        trace.time("commit-catalog", || connection.execute_batch("COMMIT"))?;
    }
    trace.record("walk-total", walk);
    report.status = if cancelled {
        "cancelled"
    } else if report.errors > 0 {
        "partial"
    } else {
        "completed"
    }
    .into();
    // Only a complete traversal is evidence of absence. Cancellation/read errors
    // preserve previous availability and all user information.
    trace.time("writer-finalize", || connection.execute_batch("BEGIN IMMEDIATE"))?;
    let write = trace.now();
    if report.status == "completed" {
        report.missing_memberships = connection.execute(
            "UPDATE root_files SET available = 0 WHERE root_id = ?1 AND seen_scan_id != ?2 AND available = 1",
            params![root_id, report.scan_id],
        )? as u64;
        report.missing_memberships += connection.execute(
            "UPDATE video_roots SET available=0 WHERE root_id=?1 AND seen_scan_id!=?2 AND available=1",
            params![root_id,report.scan_id],
        )? as u64;
    }
    connection.execute(
        "UPDATE scans SET status = ?1, finished_ms = ?2 WHERE id = ?3",
        params![report.status, timestamp_ms(), report.scan_id],
    )?;
    trace.record("write-finalize", write);
    trace.time("commit-finalize", || connection.execute_batch("COMMIT"))?;
    Ok(())
}
