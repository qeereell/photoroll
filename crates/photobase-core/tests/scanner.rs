use photobase_core::{scan_folder, ScanControl};
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    workspace: PathBuf,
    root: PathBuf,
    database: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join("photobase-core-tests");
        let unique = format!(
            "{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        );
        let workspace = base.join(unique);
        let root = workspace.join("Фото с пробелами");
        fs::create_dir_all(&root).unwrap();
        let database = workspace.join("catalog.sqlite");
        Self {
            base,
            workspace,
            root,
            database,
        }
    }

    fn put(&self, name: &str, contents: &[u8]) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn scan(&self) -> photobase_core::ScanReport {
        scan_folder(&self.root, &self.database, &ScanControl::default(), |_| {}).unwrap()
    }

    fn connection(&self) -> Connection {
        Connection::open(&self.database).unwrap()
    }

    fn available(&self) -> i64 {
        self.connection()
            .query_row(
                "SELECT COUNT(*) FROM root_files WHERE available = 1",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // All recursive cleanup is confined to this explicitly named test area.
        if let (Ok(base), Ok(workspace)) = (self.base.canonicalize(), self.workspace.canonicalize())
        {
            assert!(workspace.starts_with(&base) && workspace != base);
            let _ = fs::remove_dir_all(workspace);
        }
    }
}

#[test]
fn desktop_catalog_session_keeps_wal_between_scans_without_holding_a_transaction() {
    let fixture = Fixture::new();
    let session = photobase_core::catalog::open_catalog_session(&fixture.database).unwrap();
    let wal = fixture.database.with_extension("sqlite-wal");
    let shm = fixture.database.with_extension("sqlite-shm");
    fixture.put("session.jpg", b"first revision");

    assert_eq!(fixture.scan().added, 1);
    assert!(session.is_autocommit());
    assert!(fs::metadata(&wal).unwrap().len() > 0);
    assert!(shm.is_file());

    fixture.put("session.jpg", b"replacement of different size");
    assert_eq!(fixture.scan().changed, 1);
    assert_eq!(fixture.available(), 1);
    let revision: i64 = session
        .query_row("SELECT content_revision FROM photos", [], |row| row.get(0))
        .unwrap();
    assert_eq!(revision, 2);

    let (busy, frames, checkpointed): (i64, i64, i64) = fixture.connection()
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(busy, 0);
    assert!(frames > 0);
    assert_eq!(checkpointed, frames);

    drop(session);
    assert!(!wal.exists());
    assert!(!shm.exists());
}

#[test]
fn discovery_is_recursive_unicode_case_insensitive_and_read_only() {
    let fixture = Fixture::new();
    fixture.put(
        "Портрет.JPG",
        b"not actually an image: discovery does not decode",
    );
    fixture.put("Подпапка/снимок.heic", b"candidate only");
    fixture.put("ignore.txt", b"ignore");
    let original = fs::read(fixture.root.join("Портрет.JPG")).unwrap();
    let original_modified = fs::metadata(fixture.root.join("Портрет.JPG"))
        .unwrap()
        .modified()
        .unwrap();
    let report = fixture.scan();
    assert_eq!(report.status, "completed");
    assert_eq!(report.candidates, 2);
    assert_eq!(report.added, 2);
    assert_eq!(report.directories, 2);
    assert_eq!(report.errors, 0);
    assert_eq!(
        fs::read(fixture.root.join("Портрет.JPG")).unwrap(),
        original
    );
    assert_eq!(
        fs::metadata(fixture.root.join("Портрет.JPG"))
            .unwrap()
            .modified()
            .unwrap(),
        original_modified
    );
    assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 3);
}

#[test]
fn repeat_scan_preserves_analysis_and_detects_new_changed_and_missing() {
    let fixture = Fixture::new();
    fixture.put("same.jpg", b"same");
    fixture.put("changed.jpg", b"old");
    fixture.put("removed.jpg", b"removed");
    assert_eq!(fixture.scan().added, 3);
    fixture
        .connection()
        .execute("UPDATE photos SET metadata_state = 'ready'", [])
        .unwrap();
    let repeat = fixture.scan();
    assert_eq!((repeat.added, repeat.changed, repeat.unchanged), (0, 0, 3));
    let ready: i64 = fixture
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM photos WHERE metadata_state = 'ready'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ready, 3);
    fixture.put("changed.jpg", b"new and a different size");
    fixture.put("added.png", b"new");
    fs::remove_file(fixture.root.join("removed.jpg")).unwrap();
    let changed = fixture.scan();
    assert_eq!(
        (changed.added, changed.changed, changed.unchanged),
        (1, 1, 1)
    );
    assert_eq!(changed.missing_memberships, 1);
    assert_eq!(fixture.available(), 3);
    let stored: i64 = fixture
        .connection()
        .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        stored, 4,
        "Unavailable records are retained for user information"
    );
    let revised: i64 = fixture
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM photos WHERE content_revision = 2 AND metadata_state = 'pending'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(revised, 1);
    let unchanged_ready: i64 = fixture
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM photos WHERE content_revision = 1 AND metadata_state = 'ready'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unchanged_ready, 2);
}

#[test]
fn overlapping_roots_share_photos_and_track_availability_per_root() {
    let fixture = Fixture::new();
    fixture.put("nested/portrait.jpg", b"portrait");
    fixture.scan();
    let nested = scan_folder(
        &fixture.root.join("nested"),
        &fixture.database,
        &ScanControl::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!((nested.added, nested.unchanged), (0, 1));
    let photos: i64 = fixture
        .connection()
        .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))
        .unwrap();
    assert_eq!(photos, 1);
    assert_eq!(fixture.available(), 2);
    fs::remove_file(fixture.root.join("nested/portrait.jpg")).unwrap();
    assert_eq!(fixture.scan().missing_memberships, 1);
    assert_eq!(fixture.available(), 1);
    scan_folder(
        &fixture.root.join("nested"),
        &fixture.database,
        &ScanControl::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(fixture.available(), 0);
}

#[test]
fn cancellation_does_not_mark_unvisited_files_missing() {
    let fixture = Fixture::new();
    fixture.put("portrait.jpg", b"portrait");
    fixture.scan();
    fs::remove_file(fixture.root.join("portrait.jpg")).unwrap();
    let control = ScanControl::default();
    control.cancel();
    let cancelled = scan_folder(&fixture.root, &fixture.database, &control, |_| {}).unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.missing_memberships, 0);
    assert_eq!(fixture.available(), 1);
    assert_eq!(fixture.scan().missing_memberships, 1);
}

#[test]
fn directory_read_failure_preserves_previous_availability() {
    let fixture = Fixture::new();
    fixture.put("portrait.jpg", b"portrait");
    fixture.scan();
    let mut moved = false;
    let report = scan_folder(
        &fixture.root,
        &fixture.database,
        &ScanControl::default(),
        |_| {
            if !moved {
                fs::rename(
                    &fixture.root,
                    fixture.workspace.join("temporarily-unavailable"),
                )
                .unwrap();
                moved = true;
            }
        },
    )
    .unwrap();
    assert_eq!(report.status, "partial");
    assert_eq!(report.errors, 1);
    assert_eq!(report.missing_memberships, 0);
    assert_eq!(fixture.available(), 1);
}

#[test]
fn scan_can_be_paused_then_cancelled_without_deadlock() {
    let fixture = Fixture::new();
    fixture.put("portrait.jpg", b"portrait");
    let root = fixture.root.clone();
    let database = fixture.database.clone();
    let control = Arc::new(ScanControl::default());
    control.pause();
    let worker_control = Arc::clone(&control);
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let report = scan_folder(&root, &database, &worker_control, |progress| {
            if progress.status == "running" {
                let _ = started_tx.send(());
            }
        })
        .unwrap();
        done_tx.send(report).unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(done_rx.recv_timeout(Duration::from_millis(50)).is_err());
    control.cancel();
    let report = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(report.status, "cancelled");
    assert_eq!(report.candidates, 0);
    worker.join().unwrap();
}

#[test]
fn paused_scan_resumes_and_completes() {
    let fixture = Fixture::new();
    fixture.put("portrait.jpg", b"portrait");
    let control = ScanControl::default();
    control.pause();
    let report = scan_folder(&fixture.root, &fixture.database, &control, |_| {
        control.resume()
    })
    .unwrap();
    assert_eq!(report.status, "completed");
    assert_eq!(report.added, 1);
}

#[test]
fn refuses_catalog_in_source_before_creating_directories() {
    let fixture = Fixture::new();
    let forbidden = fixture.root.join("new-directory/catalog.sqlite");
    let error =
        scan_folder(&fixture.root, &forbidden, &ScanControl::default(), |_| {}).unwrap_err();
    assert!(error.to_string().contains("outside"));
    assert!(!fixture.root.join("new-directory").exists());
}

#[test]
fn nonexistent_source_does_not_create_catalog() {
    let fixture = Fixture::new();
    assert!(scan_folder(
        &fixture.root.join("missing"),
        &fixture.database,
        &ScanControl::default(),
        |_| {}
    )
    .is_err());
    assert!(!fixture.database.exists());
}

#[test]
fn concurrent_scans_of_same_catalog_are_rejected_and_crash_state_is_recovered() {
    let fixture = Fixture::new();
    fixture.put("portrait.jpg", b"portrait");
    let mut tested_lock = false;
    scan_folder(
        &fixture.root,
        &fixture.database,
        &ScanControl::default(),
        |progress| {
            if progress.status == "running" && !tested_lock {
                tested_lock = true;
                let error = scan_folder(
                    &fixture.root,
                    &fixture.database,
                    &ScanControl::default(),
                    |_| {},
                )
                .unwrap_err();
                assert!(error.to_string().contains("Another scan"));
            }
        },
    )
    .unwrap();
    assert!(tested_lock);
    fixture
        .connection()
        .execute(
            "INSERT INTO scans(root_id, started_ms, status) SELECT id, 0, 'running' FROM roots",
            [],
        )
        .unwrap();
    fixture.scan();
    let recovered: i64 = fixture
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM scans WHERE status = 'interrupted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recovered, 1);
}

#[cfg(windows)]
#[test]
fn ntfs_junction_is_not_followed() {
    let fixture = Fixture::new();
    let outside = fixture.workspace.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("private.jpg"), b"outside selected root").unwrap();
    let command = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let output = std::process::Command::new(command)
        .args(["/d", "/c", "mklink", "/J"])
        .arg(fixture.root.join("linked-folder"))
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Could not create test junction: {:?}",
        output
    );
    let report = fixture.scan();
    assert_eq!(report.candidates, 0);
    assert_eq!(report.skipped_links, 1);
    assert_eq!(
        fs::read(outside.join("private.jpg")).unwrap(),
        b"outside selected root"
    );
}

#[test]
fn batching_keeps_all_candidates_and_repeat_scan_is_incremental() {
    let fixture = Fixture::new();
    for index in 0..1050 {
        fixture.put(
            &format!("folder-{}/image-{index}.jpg", index / 100),
            b"candidate",
        );
    }
    let first = fixture.scan();
    assert_eq!(first.added, 1050);
    let repeat = fixture.scan();
    assert_eq!(repeat.unchanged, 1050);
    assert_eq!(repeat.added, 0);
    assert_eq!(fixture.available(), 1050);
}

#[test]
fn gallery_pages_are_bounded_search_is_literal_and_favorites_persist() {
    use photobase_core::catalog::{self, GalleryQuery};
    let fixture = Fixture::new();
    for index in 0..7 {
        fixture.put(&format!("photo-{index}.jpg"), b"candidate");
    }
    fixture.put("100%_кадр.jpg", b"literal");
    fixture.scan();
    let first = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 3,
            ..Default::default()
        },
    )
    .unwrap();
    let second = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 3,
            offset: 3,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(first.total, 8);
    assert_eq!(first.items.len(), 3);
    assert_eq!(second.items.len(), 3);
    assert!(first
        .items
        .iter()
        .all(|p| second.items.iter().all(|q| p.id != q.id)));
    let literal = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 100,
            search: "%_".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(literal.total, 1);
    let id = literal.items[0].id;
    catalog::set_favorite(&fixture.database, id, true).unwrap();
    fixture.scan();
    let favorites = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            favorite_only: true,
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(favorites.total, 1);
    assert_eq!(favorites.items[0].id, id);
    catalog::set_setting(&fixture.database, "theme", "dark").unwrap();
    assert_eq!(
        catalog::setting(&fixture.database, "theme")
            .unwrap()
            .as_deref(),
        Some("dark")
    );
    assert_eq!(catalog::list_roots(&fixture.database).unwrap()[0].count, 8);
}

#[test]
fn metadata_save_waits_for_writer_then_rechecks_revision() {
    use photobase_core::catalog::{self, GalleryQuery, PhotoDetails};
    let fixture = Fixture::new();
    fixture.put("photo.jpg", b"original");
    fixture.scan();
    let photo = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 1,
            ..Default::default()
        },
    )
    .unwrap()
    .items
    .remove(0);
    let details = PhotoDetails {
        width: 100,
        height: 200,
        taken_at: None,
        make: None,
        model: None,
        latitude: None,
        longitude: None,
        orientation: 1,
    };
    let mut writer = fixture.connection();
    let transaction = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    transaction
        .execute(
            "UPDATE photos SET content_revision=content_revision+1 WHERE id=?1",
            [photo.id],
        )
        .unwrap();
    let database = fixture.database.clone();
    let id = photo.id;
    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        result_tx
            .send(catalog::save_details(&database, &photo, &details))
            .unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    // Keep an uncommitted writer present while the second writer starts.
    // A deferred read would see the old revision and fail immediately on upgrade.
    let early = result_rx.recv_timeout(Duration::from_millis(200));
    transaction.commit().unwrap();
    worker.join().unwrap();
    assert!(
        matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
        "Metadata writer must wait before reading its revision: {early:?}"
    );
    assert!(!result_rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap());
    assert!(catalog::get_photo(&fixture.database, id)
        .unwrap()
        .details
        .is_none());
}

#[test]
fn stale_metadata_cannot_be_written_or_returned_after_file_changes() {
    use photobase_core::catalog::{self, GalleryQuery, PhotoDetails};
    let fixture = Fixture::new();
    fixture.put("photo.jpg", b"original");
    fixture.scan();
    let photo = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 1,
            ..Default::default()
        },
    )
    .unwrap()
    .items
    .remove(0);
    let details = PhotoDetails {
        width: 100,
        height: 200,
        taken_at: None,
        make: None,
        model: Some("camera".into()),
        latitude: None,
        longitude: None,
        orientation: 1,
    };
    assert!(catalog::save_details(&fixture.database, &photo, &details).unwrap());
    assert!(catalog::get_photo(&fixture.database, photo.id)
        .unwrap()
        .details
        .is_some());
    fixture.put("photo.jpg", b"different original with different dimensions");
    fixture.scan();
    assert!(catalog::get_photo(&fixture.database, photo.id)
        .unwrap()
        .details
        .is_none());
    assert!(!catalog::save_details(&fixture.database, &photo, &details).unwrap());
}

#[test]
fn schema_one_catalog_migrates_without_losing_existing_photos() {
    use photobase_core::catalog::{self, GalleryQuery};
    let fixture = Fixture::new();
    fixture.put("photo.jpg", b"original");
    fixture.scan();
    fixture.connection().execute_batch("DROP INDEX gallery_burst_time;DROP TRIGGER burst_revision;DROP TRIGGER burst_date;DROP TABLE burst_members;DROP TABLE burst_features;DROP TABLE burst_exclusions;DROP TABLE burst_cover_choices;DROP TABLE bursts;DROP TRIGGER gallery_photo_insert; DROP TRIGGER gallery_photo_change; DROP TABLE photo_gallery; DROP TABLE photo_preferences; DROP TABLE photo_details; DROP TABLE settings; PRAGMA user_version=1;").unwrap();
    catalog::ensure_catalog(&fixture.database).unwrap();
    let page = catalog::list_photos(
        &fixture.database,
        &GalleryQuery {
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(page.total, 1);
    assert!(!page.items[0].favorite);
}

#[test]
fn viewer_neighbors_follow_gallery_order_filters_and_boundaries() {
    use photobase_core::catalog::{self, GalleryQuery};
    let fixture = Fixture::new();
    for index in 0..7 {
        fixture.put(&format!("series/photo-{index}.jpg"), b"candidate");
    }
    fixture.put("other.jpg", b"another candidate");
    fixture.scan();
    for oldest_first in [false, true] {
        for search in ["", "series"] {
            let query = GalleryQuery {
                limit: 100,
                oldest_first,
                search: search.into(),
                ..Default::default()
            };
            let photos = catalog::list_photos(&fixture.database, &query)
                .unwrap()
                .items;
            for (index, photo) in photos.iter().enumerate() {
                let neighbors =
                    catalog::photo_neighbors(&fixture.database, photo.id, &query).unwrap();
                assert_eq!(
                    neighbors.previous.map(|p| p.id),
                    index.checked_sub(1).map(|previous| photos[previous].id)
                );
                assert_eq!(
                    neighbors.next.map(|p| p.id),
                    photos.get(index + 1).map(|p| p.id)
                );
            }
        }
    }
    let query = GalleryQuery {
        limit: 100,
        ..Default::default()
    };
    let photos = catalog::list_photos(&fixture.database, &query)
        .unwrap()
        .items;
    for photo in &photos[..3] {
        catalog::set_favorite(&fixture.database, photo.id, true).unwrap();
    }
    let favorites = GalleryQuery {
        favorite_only: true,
        ..query
    };
    // Removing the current photo from Favorites must not skip the next one.
    catalog::set_favorite(&fixture.database, photos[1].id, false).unwrap();
    let neighbors = catalog::photo_neighbors(&fixture.database, photos[1].id, &favorites).unwrap();
    assert_eq!(neighbors.previous.unwrap().id, photos[0].id);
    assert_eq!(neighbors.next.unwrap().id, photos[2].id);
    let root_query = GalleryQuery {
        root_id: Some(-1),
        ..Default::default()
    };
    let absent = catalog::photo_neighbors(&fixture.database, photos[0].id, &root_query).unwrap();
    assert!(absent.previous.is_none() && absent.next.is_none());
}

#[test]
fn capture_dates_periods_unknowns_devices_places_and_neighbors() {
    use photobase_core::catalog::{self, GalleryQuery, OptionsQuery, PhotoDetails};
    let f = Fixture::new();
    for i in 0..9 {
        f.put(&format!("{i}.jpg"), b"fixture");
    }
    f.scan();
    let photos = catalog::list_photos(
        &f.database,
        &GalleryQuery {
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap()
    .items;
    let dates = [
        Some("2024-02-29T23:59:59"),
        Some("2024-02-29 00:00:00"),
        Some("2024-03-01T00:00:00"),
        Some("2025-02-29T12:00:00"),
        Some("2024-12-31T23:59:59"),
        Some("2025-01-01T00:00:00"),
        Some("garbage"),
        None,
        Some("2024-02-29T23:59:59"),
    ];
    for (i, photo) in photos.iter().enumerate() {
        catalog::save_details(
            &f.database,
            photo,
            &PhotoDetails {
                width: 10,
                height: 10,
                taken_at: dates[i].map(Into::into),
                make: Some(" Canon ".into()),
                model: Some("Canon R6".into()),
                latitude: Some(43.5855),
                longitude: Some(39.7231),
                orientation: 1,
            },
        )
        .unwrap();
    }
    let q = GalleryQuery {
        limit: 100,
        ..Default::default()
    };
    let page = catalog::list_photos(&f.database, &q).unwrap();
    assert_eq!(page.items[0].id, photos[5].id); // Capture date wins over scan/id/mtime.
    assert!(page.items[6..].iter().all(|p| p.capture_day.is_none()));
    let period = GalleryQuery {
        year: Some(2024),
        month: Some(2),
        ..q.clone()
    };
    let leap = catalog::list_photos(&f.database, &period).unwrap();
    assert_eq!(leap.total, 3);
    assert_eq!(leap.items[2].id, photos[1].id); // midnight before 23:59 despite space vs T.
    let camera = catalog::gallery_options(
        &f.database,
        &OptionsQuery {
            kind: "cameras".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(camera.len(), 1);
    assert_eq!(camera[0].value, "Canon R6");
    let places = catalog::gallery_options(
        &f.database,
        &OptionsQuery {
            kind: "places".into(),
            search: "сочи".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(places.len(), 1);
    let combined = GalleryQuery {
        camera: Some(camera[0].value.clone()),
        place_id: Some(places[0].value.parse().unwrap()),
        ..period
    };
    assert_eq!(
        catalog::list_photos(&f.database, &combined).unwrap().total,
        3
    );
    assert_eq!(
        catalog::gallery_groups(&f.database, &combined).unwrap()[0].count,
        3
    );
    for oldest_first in [false, true] {
        let query = GalleryQuery {
            oldest_first,
            ..q.clone()
        };
        let items = catalog::list_photos(&f.database, &query).unwrap().items;
        assert!(items[6..].iter().all(|p| p.capture_day.is_none()));
        for (i, photo) in items.iter().enumerate() {
            let n = catalog::photo_neighbors(&f.database, photo.id, &query).unwrap();
            assert_eq!(
                n.previous.map(|p| p.id),
                i.checked_sub(1).map(|j| items[j].id)
            );
            assert_eq!(n.next.map(|p| p.id), items.get(i + 1).map(|p| p.id));
        }
    }
    for query in [
        GalleryQuery {
            month: Some(2),
            ..q.clone()
        },
        GalleryQuery {
            year: Some(2024),
            month: Some(13),
            ..q.clone()
        },
    ] {
        assert!(catalog::list_photos(&f.database, &query).is_err());
    }
    let no_match = GalleryQuery {
        camera: Some("nonexistent".into()),
        ..q
    };
    assert_eq!(
        catalog::list_photos(&f.database, &no_match).unwrap().total,
        0
    );
    let geo = photobase_core::geography::open().unwrap();
    assert!(photobase_core::geography::nearest(&geo, 0., 0.)
        .unwrap()
        .is_none());
    assert!(photobase_core::geography::nearest(&geo, 91., 0.)
        .unwrap()
        .is_none());
}

#[test]
fn multiple_people_require_current_confirmed_anchors_on_same_photo() {
    use photobase_core::catalog::{self, GalleryQuery};
    let f = Fixture::new();
    for i in 0..4 {
        f.put(&format!("{i}.jpg"), b"fixture");
    }
    f.scan();
    let photos = catalog::list_photos(
        &f.database,
        &GalleryQuery {
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap()
    .items;
    let faces = Connection::open(f.database.with_file_name("faces.sqlite")).unwrap();
    faces.execute_batch("CREATE TABLE face_anchors(person_id INTEGER,path TEXT,current INTEGER,content_revision INTEGER,size_bytes INTEGER,modified_ns TEXT,not_face INTEGER);CREATE INDEX anchor_person ON face_anchors(person_id,current,path);").unwrap();
    for (i, people) in [
        [1, 2, 3].as_slice(),
        [1].as_slice(),
        [2].as_slice(),
        [1, 2].as_slice(),
    ]
    .iter()
    .enumerate()
    {
        for person in *people {
            let p = &photos[i];
            faces
                .execute(
                    "INSERT INTO face_anchors VALUES(?1,?2,1,?3,?4,?5,?6)",
                    rusqlite::params![
                        person,
                        p.path.to_string_lossy(),
                        p.content_revision,
                        p.size_bytes as i64,
                        p.modified_ns,
                        i == 3 && *person == 2
                    ],
                )
                .unwrap();
        }
    }
    let q = GalleryQuery {
        person_ids: vec![1, 2, 2],
        limit: 100,
        ..Default::default()
    };
    let result = catalog::list_photos(&f.database, &q).unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.items[0].id, photos[0].id);
    assert_eq!(
        catalog::gallery_groups(&f.database, &q)
            .unwrap()
            .iter()
            .map(|d| d.count)
            .sum::<u64>(),
        1
    );
    let n = catalog::photo_neighbors(&f.database, photos[0].id, &q).unwrap();
    assert!(n.next.is_none() && n.previous.is_none());
    faces
        .execute(
            "UPDATE face_anchors SET content_revision=2 WHERE person_id=2",
            [],
        )
        .unwrap();
    assert_eq!(catalog::list_photos(&f.database, &q).unwrap().total, 0);
}

#[test]
fn schema_two_migration_snapshots_and_preserves_details_preferences_and_settings() {
    use photobase_core::catalog::{self, GalleryQuery, PhotoDetails};
    let f = Fixture::new();
    f.put("original.jpg", b"unchanged original");
    f.scan();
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
    catalog::save_details(
        &f.database,
        &photo,
        &PhotoDetails {
            width: 10,
            height: 10,
            taken_at: Some("2024-12-31T23:59:59".into()),
            make: None,
            model: Some("Camera".into()),
            latitude: None,
            longitude: None,
            orientation: 1,
        },
    )
    .unwrap();
    catalog::set_favorite(&f.database, photo.id, true).unwrap();
    catalog::set_setting(&f.database, "accent", "preserved").unwrap();
    f.connection().execute_batch("DROP INDEX gallery_burst_time;DROP TRIGGER burst_revision;DROP TRIGGER burst_date;DROP TABLE burst_members;DROP TABLE burst_features;DROP TABLE burst_exclusions;DROP TABLE burst_cover_choices;DROP TABLE bursts;DROP TRIGGER gallery_photo_insert;DROP TRIGGER gallery_photo_change;DROP TRIGGER gallery_details_insert;DROP TRIGGER gallery_details_update;DROP TRIGGER gallery_details_delete;DROP TABLE photo_gallery;PRAGMA user_version=2;").unwrap();
    catalog::ensure_catalog(&f.database).unwrap();
    let backup = f
        .database
        .with_file_name("catalog.sqlite.before-gallery-v2.sqlite");
    let snapshot = fs::read(&backup).unwrap();
    let old = Connection::open(&backup).unwrap();
    assert_eq!(
        old.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        2
    );
    let migrated = catalog::get_photo(&f.database, photo.id).unwrap();
    assert_eq!(migrated.capture_day.as_deref(), Some("2024-12-31"));
    assert!(migrated.favorite);
    assert_eq!(
        migrated.details.unwrap().taken_at.as_deref(),
        Some("2024-12-31T23:59:59")
    );
    assert_eq!(
        catalog::setting(&f.database, "accent").unwrap().as_deref(),
        Some("preserved")
    );
    catalog::ensure_catalog(&f.database).unwrap();
    assert_eq!(snapshot, fs::read(&backup).unwrap());
    assert_eq!(
        fs::read(f.root.join("original.jpg")).unwrap(),
        b"unchanged original"
    );
}
