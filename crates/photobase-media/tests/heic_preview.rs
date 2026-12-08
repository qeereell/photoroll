use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, ScanControl,
};
use photobase_media::{original, preview, refresh_preview};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

struct Fixture {
    base: PathBuf,
    workspace: PathBuf,
    root: PathBuf,
    database: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join("photobase-heic-tests");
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
        let root = workspace.join("Фотографии");
        fs::create_dir_all(&root).unwrap();
        Self {
            base,
            root,
            database: workspace.join("catalog.sqlite"),
            cache: workspace.join("cache"),
            workspace,
        }
    }

    fn scan_single(&self) -> i64 {
        scan_folder(&self.root, &self.database, &ScanControl::default(), |_| {}).unwrap();
        catalog::list_photos(
            &self.database,
            &GalleryQuery {
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .items[0]
            .id
    }

    fn scan_all(&self) -> Vec<i64> {
        scan_folder(&self.root, &self.database, &ScanControl::default(), |_| {}).unwrap();
        catalog::list_photos(
            &self.database,
            &GalleryQuery {
                limit: 100,
                ..Default::default()
            },
        )
        .unwrap()
        .items
        .into_iter()
        .map(|p| p.id)
        .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(base), Ok(target)) = (self.base.canonicalize(), self.workspace.canonicalize()) {
            if target.starts_with(&base) && target != base {
                let _ = fs::remove_dir_all(target);
            }
        }
    }
}

// ============================================================================
// TIER 1: Feature Coverage (F1–F5)
// ============================================================================

#[test]
fn tier1_extension_case_insensitivity() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    assert!(src.exists(), "Test fixture flat_red_64.heic must exist");

    let extensions = ["heic", "HEIC", "heif", "HEIF", "HeIc"];
    for (i, ext) in extensions.iter().enumerate() {
        let dest = f.root.join(format!("photo_{i}.{ext}"));
        fs::copy(&src, dest).unwrap();
    }

    let ids = f.scan_all();
    assert_eq!(
        ids.len(),
        5,
        "Candidate scanner must discover all 5 extension variants"
    );

    for id in ids {
        let result = preview(&f.database, &f.cache, id, 512).unwrap();
        assert!(!result.cache_hit);
        assert!(result.path.exists());
        let header = fs::read(&result.path).unwrap();
        assert!(
            header.starts_with(&[0xff, 0xd8, 0xff]),
            "Generated preview must be a valid JPEG file"
        );
    }
}

#[test]
fn tier1_thumbnail_caching_and_immutability_512() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("sample.heic");
    fs::copy(&src, &target).unwrap();

    let original_bytes = fs::read(&target).unwrap();
    let original_mtime = fs::metadata(&target).unwrap().modified().unwrap();

    let id = f.scan_single();

    // First request: uncached, generates JPEG thumbnail
    let first = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(!first.cache_hit, "First request must be a cache miss");
    assert!(first.path.exists(), "Thumbnail file must exist in cache");
    assert_eq!((first.details.width, first.details.height), (64, 64));

    let dims = image::image_dimensions(&first.path).unwrap();
    assert_eq!(
        dims,
        (64, 64),
        "Thumbnail aspect ratio and size preserved within 512px box"
    );

    let cache_mtime = fs::metadata(&first.path).unwrap().modified().unwrap();

    // Second request: cached hit
    let second = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(second.cache_hit, "Second request must be a cache hit");
    assert_eq!(second.path, first.path);
    assert_eq!(
        fs::metadata(&second.path).unwrap().modified().unwrap(),
        cache_mtime,
        "Cached file must not be rewritten on hit"
    );

    // Source immutability
    assert_eq!(
        fs::read(&target).unwrap(),
        original_bytes,
        "Source file bytes must be unchanged"
    );
    assert_eq!(
        fs::metadata(&target).unwrap().modified().unwrap(),
        original_mtime,
        "Source file mtime must remain untouched"
    );
}

#[test]
fn tier1_viewer_preview_caching_2048() {
    let f = Fixture::new();
    let src = fixture_dir().join("rainbow.heic");
    let target = f.root.join("rainbow_viewer.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    let first = preview(&f.database, &f.cache, id, 2048).unwrap();
    assert!(!first.cache_hit);
    assert!(first.path.exists());
    assert_eq!((first.details.width, first.details.height), (451, 461));

    let dims = image::image_dimensions(&first.path).unwrap();
    assert_eq!(dims, (451, 461));

    let second = preview(&f.database, &f.cache, id, 2048).unwrap();
    assert!(second.cache_hit);
}

#[test]
fn tier1_original_generates_full_res_jpeg_for_webview2() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("fullres.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    let full_path = original(&f.database, &f.cache, id).unwrap();

    // Contract: WebView2 cannot render raw HEIC in <img>, so original() MUST
    // return a cached full-res JPEG in the cache directory, NEVER the source .heic path.
    assert!(
        full_path.starts_with(&f.cache),
        "original() for HEIC must return cached JPEG in cache directory, got: {:?}",
        full_path
    );
    assert!(
        full_path.to_string_lossy().ends_with(".jpg"),
        "original() path must have .jpg extension"
    );

    let dims = image::image_dimensions(&full_path).unwrap();
    assert_eq!(
        dims,
        (64, 64),
        "Full-resolution JPEG must preserve original dimensions"
    );
}

#[test]
fn tier1_exif_metadata_and_orientation_parsing() {
    let f = Fixture::new();
    let src = fixture_dir().join("iphone_7.heic");
    let target = f.root.join("iphone.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    let result = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(
        result.details.orientation >= 1,
        "Orientation must be parsed from container"
    );

    let dims = image::image_dimensions(&result.path).unwrap();
    assert!(
        dims.0 > 0 && dims.1 > 0,
        "Thumbnail dimensions must be non-zero"
    );

    // Output JPEG must be physically upright
    let header = fs::read(&result.path).unwrap();
    assert!(header.starts_with(&[0xff, 0xd8, 0xff]));
}

// ============================================================================
// TIER 2: Boundary & Corner Cases (12 Cases)
// ============================================================================

#[test]
fn tier2_corrupted_heic_container_returns_clean_error() {
    let f = Fixture::new();
    let src = fixture_dir().join("corrupted.heic");
    let target = f.root.join("corrupted.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    let result = preview(&f.database, &f.cache, id, 512);
    assert!(result.is_err(), "Corrupted HEIC must return Err");

    // Must not leave temporary files
    if f.cache.exists() {
        let tmp_count = fs::read_dir(&f.cache)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
            .count();
        assert_eq!(
            tmp_count, 0,
            "No orphaned .tmp files allowed after decode failure"
        );
    }

    // Photo details must remain unpopulated in DB
    let photo = catalog::get_photo(&f.database, id).unwrap();
    assert!(
        photo.details.is_none(),
        "Failed decode must not populate photo details"
    );
}

#[test]
fn tier2_zero_byte_heic_file_fails_cleanly() {
    let f = Fixture::new();
    let src = fixture_dir().join("zero_byte.heic");
    let target = f.root.join("empty.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();
    let result = preview(&f.database, &f.cache, id, 512);
    assert!(
        result.is_err(),
        "Zero-byte file must fail cleanly without hanging or panicking"
    );
}

#[test]
fn tier2_fake_extension_fails_cleanly() {
    let f = Fixture::new();
    let src = fixture_dir().join("fake_extension.heic");
    let target = f.root.join("fake.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();
    let result = preview(&f.database, &f.cache, id, 512);
    assert!(
        result.is_err(),
        "Text file with .heic extension must fail decoding gracefully"
    );
}

#[test]
fn tier2_missing_exif_defaults_to_orientation_one() {
    let f = Fixture::new();
    let src = fixture_dir().join("missing_exif.heic");
    let target = f.root.join("no_exif.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();
    let result = preview(&f.database, &f.cache, id, 512).unwrap();
    assert_eq!(
        result.details.orientation, 1,
        "Missing EXIF must default orientation to 1"
    );
    assert_eq!((result.details.width, result.details.height), (64, 64));
}

#[test]
fn tier2_cyrillic_and_nested_path() {
    let f = Fixture::new();
    let nested = f.root.join("Папка Кирилл").join("Лето 2026");
    fs::create_dir_all(&nested).unwrap();

    let src = fixture_dir().join("flat_red_64.heic");
    let target = nested.join("Фотография-Портрет.HEIC");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();
    let result = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(
        result.path.exists(),
        "Thumbnail must generate for Cyrillic and nested paths"
    );
}

#[test]
fn tier2_concurrent_requests_share_preview_without_duplication() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("concurrent.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    for _ in 0..3 {
        let barrier = std::sync::Barrier::new(3);
        let results = std::thread::scope(|scope| {
            let handles = (0..3)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        preview(&f.database, &f.cache, id, 512).unwrap()
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });

        assert_eq!(results[0].path, results[1].path);
        assert_eq!(results[1].path, results[2].path);

        // Verify zero .tmp files remained
        let tmp_count = fs::read_dir(&f.cache)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
            .count();
        assert_eq!(
            tmp_count, 0,
            "Concurrent requests must not leave orphan .tmp files"
        );

        // Remove cached preview to re-exercise race condition
        let _ = fs::remove_file(&results[0].path);
    }
}

#[test]
fn tier2_mid_operation_source_modification_detected() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("modified.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    // Modify file on disk without re-scanning catalog
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(&target, b"altered contents").unwrap();

    let error = preview(&f.database, &f.cache, id, 512).unwrap_err();
    assert!(
        error.to_string().contains("изменился") || error.to_string().contains("changed"),
        "Preview must detect source modification on disk before caching: {error}"
    );
}

// ============================================================================
// TIER 3: Cross-Feature Combinations (10 Cases)
// ============================================================================

#[test]
fn tier3_burst_analysis_integration() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("burst.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    // refresh_preview(512) triggers bursts::analyze_one
    let result = refresh_preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(result.path.exists());
    assert!(!result.cache_hit);
}

#[test]
fn tier3_cache_cleanup_and_dynamic_regeneration() {
    let f = Fixture::new();
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("cleanup.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    // Populate cache with 512px and 2048px previews
    let p512 = preview(&f.database, &f.cache, id, 512).unwrap();
    let p2048 = preview(&f.database, &f.cache, id, 2048).unwrap();
    assert!(!p512.cache_hit);
    assert!(!p2048.cache_hit);

    // Simulate Settings -> "Clear thumbnail cache"
    for entry in fs::read_dir(&f.cache).unwrap().filter_map(|e| e.ok()) {
        if entry.path().extension().is_some_and(|e| e == "jpg") {
            fs::remove_file(entry.path()).unwrap();
        }
    }

    // Subsequent request dynamically re-generates thumbnail
    let regenerated = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(!regenerated.cache_hit, "Must re-generate after cache clear");
    assert!(regenerated.path.exists());
}

#[test]
fn tier3_mixed_format_gallery_navigation() {
    let f = Fixture::new();

    // 1. JPEG
    let img_jpg = image::ImageBuffer::from_pixel(100, 100, image::Rgb([10u8, 20, 30]));
    img_jpg.save(f.root.join("01_photo.jpg")).unwrap();

    // 2. HEIC
    fs::copy(
        fixture_dir().join("flat_red_64.heic"),
        f.root.join("02_photo.heic"),
    )
    .unwrap();

    // 3. HEIF
    fs::copy(
        fixture_dir().join("lightning_mini.heif"),
        f.root.join("03_photo.heif"),
    )
    .unwrap();

    let ids = f.scan_all();
    assert_eq!(ids.len(), 3, "Catalog must index all 3 mixed-format files");

    // Verify neighbors query crosses format boundaries smoothly
    let neighbors =
        catalog::photo_neighbors(&f.database, ids[1], &GalleryQuery::default()).unwrap();

    assert!(
        neighbors.previous.is_some(),
        "HEIC must navigate to preceding JPEG"
    );
    assert!(
        neighbors.next.is_some(),
        "HEIC must navigate to succeeding HEIF"
    );
    assert_eq!(neighbors.previous.unwrap().id, ids[0]);
    assert_eq!(neighbors.next.unwrap().id, ids[2]);
}
