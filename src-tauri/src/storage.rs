//! Storage disk usage calculation and data cleanup routines for Photo Roll.

use serde::{Deserialize, Serialize};
use std::path::Path;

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

/// Performs a full catalog and data reset.
/// Safely deletes all thumbnail cache files and directories, recreates empty `cache` and `cache/faces`.
/// Deletes all SQLite database files in `data` (including `-wal`, `-shm`, queues, and migration backups).
/// Re-initializes clean SQLite schema for catalog and faces.
/// User original photo directories on disk remain untouched.
pub fn reset_data(
    data: &Path,
    cache: &Path,
    database: &Path,
    identities: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // 1. Purge thumbnail cache and recreate clean empty directory structure
    if cache.exists() {
        let mut removed = false;
        for _ in 0..3 {
            if std::fs::remove_dir_all(cache).is_ok() {
                removed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !removed {
            if let Ok(entries) = std::fs::read_dir(cache) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        let _ = std::fs::remove_dir_all(&p);
                    } else {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }
    std::fs::create_dir_all(cache)?;
    std::fs::create_dir_all(cache.join("faces"))?;

    // 2. Delete all SQLite database and journal files in data directory
    if data.exists() {
        if let Ok(entries) = std::fs::read_dir(data) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if name_str.contains(".sqlite") {
                        let mut deleted = false;
                        for _ in 0..3 {
                            if std::fs::remove_file(&path).is_ok() {
                                deleted = true;
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                        if !deleted {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                }
            }
        }
    }
    std::fs::create_dir_all(data)?;

    // 3. Reinitialize fresh schema
    photobase_core::catalog::ensure_catalog(database)?;
    drop(photobase_faces::people::PeopleStore::open(
        identities, database,
    )?);

    Ok(())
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

        reset_data(&data, &cache, &database, &identities).expect("reset_data failed");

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
}
