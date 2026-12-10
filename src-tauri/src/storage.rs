//! Storage disk usage calculation and data cleanup routines for Photo Roll.

use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageUsage {
    pub thumbnail_cache_bytes: u64,
    pub database_bytes: u64,
    pub total_bytes: u64,
}

/// Recursively sums the size of all files in the given directory.
/// Gracefully handles transient/missing files.
fn dir_size_recursive(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    total = total.saturating_add(dir_size_recursive(&entry.path()));
                } else if file_type.is_file() {
                    if let Ok(metadata) = entry.metadata() {
                        total = total.saturating_add(metadata.len());
                    }
                }
            }
        }
    }
    total
}

/// Calculates the total size of SQLite database files in the given data directory.
/// Matches any file containing `.sqlite` (including `-wal`, `-shm`, migration files).
fn database_size(data: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(data) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_file() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if name_str.contains(".sqlite") {
                        if let Ok(metadata) = entry.metadata() {
                            total = total.saturating_add(metadata.len());
                        }
                    }
                }
            }
        }
    }
    total
}

/// Calculates storage usage by breaking down the thumbnail cache and database sizes.
pub fn calculate_storage_usage(data: &Path, cache: &Path) -> std::io::Result<StorageUsage> {
    let thumbnail_cache_bytes = dir_size_recursive(cache);
    let database_bytes = database_size(data);
    let total_bytes = thumbnail_cache_bytes.saturating_add(database_bytes);
    Ok(StorageUsage {
        thumbnail_cache_bytes,
        database_bytes,
        total_bytes,
    })
}

/// Clears root thumbnail files (`v2-*.jpg` and `.tmp` files) in `cache`.
/// Preserves the `faces/` directory and any subdirectories.
/// Continues loop without aborting if individual files fail to delete (e.g. locked on Windows).
pub fn clear_thumbnails(cache: &Path) -> std::io::Result<()> {
    if !cache.exists() {
        return Ok(());
    }
    let entries = std::fs::read_dir(cache)?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if ((name.starts_with("v2-") || name.starts_with("video-")) && name.ends_with(".jpg"))
                || name.ends_with(".tmp")
            {
                // Ignore errors on Windows if file is temporarily locked by WebView2
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Ok(())
}

const PENDING_RESET: &str = "catalog-reset-pending";
const COMPLETED_RESET: &str = "catalog-reset-completed";
const INSTALLING: &str = "installing";
const CATALOG: &str = "catalog.sqlite";
const FACES: &str = "faces.sqlite";
const THUMBNAILS: &str = "thumbnails";
const SQLITE_SUFFIXES: &[&str] = &["", "-wal", "-shm", "-journal"];
const RESET_DATABASES: &[&str] = &[
    "media-queue.sqlite",
    "face-queue.sqlite",
    CATALOG,
    FACES,
    "catalog.sqlite.before-gallery-v2.sqlite",
    "catalog.sqlite.before-stacks-v3.sqlite",
    "faces.sqlite.before-refinement-v2.sqlite",
];

type ResetResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn absent_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn reset_pending(data: &Path) -> io::Result<bool> {
    data.join(PENDING_RESET).try_exists()
}

/// Recover under the profile lock, before any SQLite connection can create or modify files.
pub fn recover_reset(data: &Path) -> io::Result<()> {
    let pending = data.join(PENDING_RESET);
    if pending.try_exists()? {
        let installing = pending.join(INSTALLING);
        if installing.try_exists()? {
            // All originals were moved before this marker. Only fresh data can be here.
            for database in [CATALOG, FACES] {
                for suffix in SQLITE_SUFFIXES {
                    absent_ok(fs::remove_file(data.join(format!("{database}{suffix}"))))?;
                }
            }
            absent_ok(fs::remove_dir_all(data.join(THUMBNAILS)))?;
            fs::remove_dir(installing)?;
        }
        for entry in fs::read_dir(&pending)? {
            let entry = entry?;
            let destination = data.join(entry.file_name());
            if destination.try_exists()? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    destination.display().to_string(),
                ));
            }
            fs::rename(entry.path(), destination)?;
        }
        fs::remove_dir(&pending)?;
    }
    // At this point committed data can only be in the cleanup directory.
    let _ = fs::remove_dir_all(data.join(COMPLETED_RESET));
    Ok(())
}

fn stage_original(data: &Path, pending: &Path, name: &str) -> io::Result<()> {
    let from = data.join(name);
    if from.try_exists()? {
        fs::rename(from, pending.join(name)).map_err(|error| {
            let message = if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
                format!("Файл {name} занят. Закройте программу, которая использует этот файл, и повторите сброс.")
            } else {
                format!("Не удалось переместить {name}: {error}")
            };
            io::Error::new(error.kind(), message)
        })?;
    }
    Ok(())
}

/// Move the old library together, then open a fresh session before committing.
/// A stopped process leaves a pending directory which is rolled back on startup.
pub fn reset_data(data: &Path, settings: &[(String, String)]) -> ResetResult<rusqlite::Connection> {
    let pending = data.join(PENDING_RESET);
    let completed = data.join(COMPLETED_RESET);
    absent_ok(fs::remove_dir_all(&completed))
        .and_then(|_| fs::create_dir(&pending))
        .map_err(|error| format!("Сброс не начат. Не удалось подготовить папку сброса: {error}"))?;
    let result: ResetResult<_> = (|| {
        for database in RESET_DATABASES {
            for suffix in SQLITE_SUFFIXES {
                stage_original(data, &pending, &format!("{database}{suffix}"))?;
            }
        }
        stage_original(data, &pending, THUMBNAILS)?;
        fs::create_dir(pending.join(INSTALLING))?;

        fs::create_dir_all(data.join(THUMBNAILS).join("faces"))?;
        let database = data.join(CATALOG);
        let mut session = photobase_core::catalog::open_catalog_session(&database)?;
        let transaction = session.transaction()?;
        for (key, value) in settings {
            transaction.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)",
                (key, value),
            )?;
        }
        transaction.commit()?;
        drop(photobase_faces::people::PeopleStore::open(
            &data.join(FACES),
            &database,
        )?);

        // The atomic directory rename is the commit point. Recovery will only discard
        // the old copy after this point, even if the process exits during cleanup.
        fs::rename(&pending, &completed)?;
        Ok(session)
    })();

    match result {
        Ok(session) => {
            let _ = fs::remove_dir_all(completed);
            Ok(session)
        }
        Err(error) => {
            recover_reset(data).map_err(|recovery| {
                format!("Сбой сброса ({error}). Не удалось восстановить каталог ({recovery}). Закройте программы, использующие файлы каталога, и перезапустите Photo Roll.")
            })?;
            Err(format!("Сброс не выполнен. Каталог и отметки людей сохранены. {error}").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempTestDir(PathBuf);
    impl TempTestDir {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let count = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "{}-{}-{}-{}",
                prefix,
                std::process::id(),
                count,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_calculate_storage_usage() {
        let temp = TempTestDir::new("test-calc-storage");
        let data = temp.path().join("data");
        let cache = data.join("thumbnails");
        let faces = cache.join("faces");
        std::fs::create_dir_all(&faces).unwrap();

        // Populate thumbnail files
        std::fs::write(cache.join("v2-1-0-512.jpg"), vec![0u8; 1024]).unwrap();
        std::fs::write(faces.join("face1.jpg"), vec![0u8; 256]).unwrap();

        // Populate database files and non-database file
        std::fs::write(data.join("catalog.sqlite"), vec![0u8; 2048]).unwrap();
        std::fs::write(data.join("catalog.sqlite-wal"), vec![0u8; 512]).unwrap();
        std::fs::write(data.join("media-queue.sqlite"), vec![0u8; 128]).unwrap();
        std::fs::write(data.join("readme.txt"), vec![0u8; 4096]).unwrap();

        let usage = calculate_storage_usage(&data, &cache).expect("Usage calculation failed");
        assert_eq!(usage.thumbnail_cache_bytes, 1280);
        assert_eq!(usage.database_bytes, 2688);
        assert_eq!(usage.total_bytes, 3968);
    }

    #[test]
    fn test_calculate_storage_usage_non_existent_dirs() {
        let temp = TempTestDir::new("test-calc-storage-empty");
        let data = temp.path().join("does-not-exist-data");
        let cache = temp.path().join("does-not-exist-cache");

        let usage = calculate_storage_usage(&data, &cache).expect("Should succeed on missing dirs");
        assert_eq!(usage.thumbnail_cache_bytes, 0);
        assert_eq!(usage.database_bytes, 0);
        assert_eq!(usage.total_bytes, 0);
    }

    #[test]
    fn test_clear_thumbnails_preserves_faces_folder() {
        let temp = TempTestDir::new("test-clear-thumbs");
        let cache = temp.path().join("thumbnails");
        let faces = cache.join("faces");
        std::fs::create_dir_all(&faces).unwrap();

        std::fs::write(cache.join("v2-10-1-512.jpg"), b"thumb-512").unwrap();
        std::fs::write(cache.join("v2-10-1-2048.jpg"), b"thumb-2048").unwrap();
        std::fs::write(cache.join("active-render.tmp"), b"transient-tmp").unwrap();
        std::fs::write(faces.join("person-hash.jpg"), b"face-crop-data").unwrap();

        clear_thumbnails(&cache).expect("Clear thumbnails failed");

        assert!(!cache.join("v2-10-1-512.jpg").exists());
        assert!(!cache.join("v2-10-1-2048.jpg").exists());
        assert!(!cache.join("active-render.tmp").exists());

        assert!(faces.exists(), "faces/ directory must be preserved");
        assert!(
            faces.join("person-hash.jpg").exists(),
            "face crop files must be preserved"
        );
        let face_content = std::fs::read(faces.join("person-hash.jpg")).unwrap();
        assert_eq!(face_content, b"face-crop-data");
    }

    #[test]
    fn test_reset_data_recreates_valid_schema() {
        let temp = TempTestDir::new("test-reset-data");
        let data = temp.path().join("data");
        let cache = data.join("thumbnails");
        let database = data.join("catalog.sqlite");
        let identities = data.join("faces.sqlite");

        // User original photo folder outside data
        let user_photos = temp.path().join("user_photos");
        std::fs::create_dir_all(&user_photos).unwrap();
        let original_photo = user_photos.join("vacation.jpg");
        std::fs::write(&original_photo, b"original-photo-bits").unwrap();

        // Create initial dummy cache and DB files
        let faces = cache.join("faces");
        std::fs::create_dir_all(&faces).unwrap();
        std::fs::write(cache.join("v2-old-512.jpg"), b"old-thumb").unwrap();
        std::fs::write(faces.join("old-face.jpg"), b"old-face").unwrap();
        std::fs::write(data.join("catalog.sqlite"), b"corrupted-or-old-db").unwrap();
        std::fs::write(data.join("catalog.sqlite-wal"), b"old-wal").unwrap();
        std::fs::write(data.join("media-queue.sqlite"), b"old-queue").unwrap();

        drop(reset_data(&data, &[("theme".into(), "dark".into())]).expect("reset_data failed"));

        // 1. User original photo remains untouched
        assert!(original_photo.exists());
        assert_eq!(
            std::fs::read(&original_photo).unwrap(),
            b"original-photo-bits"
        );

        // 2. Old thumbnails and old media-queue are gone
        assert!(!cache.join("v2-old-512.jpg").exists());
        assert!(!faces.join("old-face.jpg").exists());
        assert!(!data.join("media-queue.sqlite").exists());
        assert!(!data.join("catalog.sqlite-wal").exists());

        // 3. Cache directory and faces subfolder are present
        assert!(cache.is_dir());
        assert!(faces.is_dir());

        // 4. Fresh valid catalog SQLite database initialized with user_version = 4
        assert!(database.is_file());
        let conn = rusqlite::Connection::open(&database).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4);
        let photos_table: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='photos'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(photos_table, 1);
        assert_eq!(
            conn.query_row("SELECT value FROM settings WHERE key='theme'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "dark"
        );

        // 5. Fresh valid faces SQLite database initialized with people table
        assert!(identities.is_file());
        let conn_id = rusqlite::Connection::open(&identities).unwrap();
        let people_table: i64 = conn_id
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='people'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(people_table, 1);

        // 6. Updated storage usage shows zero thumbnails and valid database bytes
        let usage = calculate_storage_usage(&data, &cache).unwrap();
        assert_eq!(usage.thumbnail_cache_bytes, 0);
        assert!(usage.database_bytes > 0);
        assert_eq!(usage.total_bytes, usage.database_bytes);
    }

    #[test]
    fn interrupted_reset_restores_sqlite_sidecars_and_cache() {
        let temp = TempTestDir::new("recover-reset");
        let data = temp.path();
        let pending = data.join(PENDING_RESET);
        fs::create_dir_all(pending.join(INSTALLING)).unwrap();
        fs::create_dir_all(pending.join(THUMBNAILS).join("faces")).unwrap();
        let files = [
            CATALOG,
            "catalog.sqlite-wal",
            "catalog.sqlite-shm",
            FACES,
            "faces.sqlite-journal",
            "media-queue.sqlite",
            "thumbnails/faces/portrait.jpg",
        ];
        for name in files {
            fs::write(pending.join(name), name).unwrap();
        }
        fs::create_dir_all(data.join(THUMBNAILS).join("faces")).unwrap();
        for name in [CATALOG, "faces.sqlite-wal", "thumbnails/faces/fresh.jpg"] {
            fs::write(data.join(name), b"incomplete reset").unwrap();
        }

        recover_reset(data).unwrap();
        recover_reset(data).unwrap();
        for name in files {
            assert_eq!(fs::read(data.join(name)).unwrap(), name.as_bytes());
        }
        assert!(!data.join("faces.sqlite-wal").exists());
        assert!(!data.join("thumbnails/faces/fresh.jpg").exists());
        assert!(!pending.exists());
    }

    #[test]
    fn committed_reset_only_removes_the_retired_files() {
        let temp = TempTestDir::new("clean-committed-reset");
        let data = temp.path();
        let completed = data.join(COMPLETED_RESET);
        fs::create_dir_all(completed.join(INSTALLING)).unwrap();
        fs::write(completed.join(CATALOG), b"previous catalog").unwrap();
        fs::write(data.join(CATALOG), b"fresh catalog").unwrap();

        recover_reset(data).unwrap();
        assert_eq!(fs::read(data.join(CATALOG)).unwrap(), b"fresh catalog");
        assert!(!completed.exists());
    }

    #[cfg(windows)]
    #[test]
    fn locked_wal_rolls_back_without_losing_committed_rows() {
        use rusqlite::config::DbConfig;
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let temp = TempTestDir::new("reset-locked-wal");
        let data = temp.path();
        let database = data.join(CATALOG);
        let conn = photobase_core::catalog::open_catalog_session(&database).unwrap();
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .unwrap();
        conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO settings VALUES ('theme', 'dark');",
        )
        .unwrap();
        drop(conn);

        let queue = data.join("media-queue.sqlite");
        fs::write(&queue, b"old queue").unwrap();
        let wal = data.join("catalog.sqlite-wal");
        let before = fs::read(&wal).unwrap();
        assert!(!before.is_empty());
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .open(&wal)
            .unwrap();

        let failure = reset_data(data, &[]).unwrap_err().to_string();
        assert!(failure.contains("catalog.sqlite-wal"), "{failure}");
        assert!(!reset_pending(data).unwrap());
        assert_eq!(fs::read(&queue).unwrap(), b"old queue");
        assert_eq!(fs::read(&wal).unwrap(), before);
        drop(lock);

        let restored = photobase_core::catalog::open_catalog_session(&database).unwrap();
        let value: String = restored
            .query_row("SELECT value FROM settings WHERE key='theme'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "dark");
    }
}
