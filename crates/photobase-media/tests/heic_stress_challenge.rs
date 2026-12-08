use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, ScanControl,
};
use photobase_media::{original, preview};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1000);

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
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join("photobase-heic-stress");
        let unique = format!(
            "{}-{}-{}-{}",
            name,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        );
        let workspace = base.join(unique);
        let root = workspace.join("Photos");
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

// ----------------------------------------------------------------------------
// Challenge 1: Systematic Truncation & Byte Fuzzing of Valid HEIC Files
// ----------------------------------------------------------------------------
#[test]
fn challenge_systematic_truncation_fuzzing() {
    let f = Fixture::new("trunc_fuzz");
    let src = fixture_dir().join("flat_red_64.heic");
    let original_bytes = fs::read(&src).unwrap();

    let truncation_points = [
        0, 1, 2, 4, 8, 12, 16, 24, 32, 48, 64, 100, 200, 500, 1000, 2000,
    ];

    for &trunc_len in &truncation_points {
        let len = trunc_len.min(original_bytes.len());
        let truncated_data = &original_bytes[..len];

        let target = f.root.join(format!("trunc_{len}.heic"));
        fs::write(&target, truncated_data).unwrap();

        let id = f.scan_single();
        let res = preview(&f.database, &f.cache, id, 512);

        // All truncations must return clean error without panic
        if len < original_bytes.len() {
            assert!(
                res.is_err(),
                "Truncation at {len} bytes must fail decoding cleanly, got: {res:?}"
            );
        }

        // Verify no orphan .tmp files
        if f.cache.exists() {
            let tmp_count = fs::read_dir(&f.cache)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
                .count();
            assert_eq!(
                tmp_count, 0,
                "No orphan .tmp files allowed after truncation at {len} bytes"
            );
        }

        // Clean up file for next iteration
        let _ = fs::remove_file(&target);
        let _ = fs::remove_file(&f.database);
    }
}

// ----------------------------------------------------------------------------
// Challenge 2: Corrupted Bitstream Mutations (Bit-Flipping Fuzzing)
// ----------------------------------------------------------------------------
#[test]
fn challenge_bit_flip_fuzzing() {
    let f = Fixture::new("bit_flip");
    let src = fixture_dir().join("flat_red_64.heic");
    let original_bytes = fs::read(&src).unwrap();

    // Mutate bytes at header, meta box, and mdat payload
    let offsets_to_corrupt = [0, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2000];

    for &offset in &offsets_to_corrupt {
        if offset >= original_bytes.len() {
            continue;
        }
        let mut corrupted = original_bytes.clone();
        corrupted[offset] ^= 0xFF; // Flip all bits at this offset

        let target = f.root.join(format!("corrupt_offset_{offset}.heic"));
        fs::write(&target, &corrupted).unwrap();

        let id = f.scan_single();
        let res = preview(&f.database, &f.cache, id, 512);

        // If it fails, it must fail cleanly without panic
        if let Err(e) = res {
            assert!(
                !e.to_string().is_empty(),
                "Error string must not be empty on offset {offset}"
            );
        }

        // Verify 0 orphan .tmp files
        if f.cache.exists() {
            let tmp_count = fs::read_dir(&f.cache)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
                .count();
            assert_eq!(tmp_count, 0, "No orphan .tmp files at offset {offset}");
        }

        let _ = fs::remove_file(&target);
        let _ = fs::remove_file(&f.database);
    }
}

// ----------------------------------------------------------------------------
// Challenge 3: Heavy Multi-Threaded Contention (16 Threads Simultaneous)
// ----------------------------------------------------------------------------
#[test]
fn challenge_high_concurrency_race_conditions() {
    let f = Fixture::new("high_concurrency");
    let src = fixture_dir().join("rainbow.heic");
    let target = f.root.join("rainbow_concurrent.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    // 16 concurrent threads race on preview(512)
    const THREAD_COUNT: usize = 16;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREAD_COUNT));
    let db = &f.database;
    let cache = &f.cache;

    let results = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(THREAD_COUNT);
        for _ in 0..THREAD_COUNT {
            let b = barrier.clone();
            handles.push(scope.spawn(move || {
                b.wait();
                preview(db, cache, id, 512).unwrap()
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });

    // All threads must return the exact same canonical path
    let canonical_path = &results[0].path;
    assert!(canonical_path.exists());
    for (i, res) in results.iter().enumerate() {
        assert_eq!(
            &res.path, canonical_path,
            "Thread {i} returned divergent path"
        );
        assert_eq!(res.details.width, 451);
        assert_eq!(res.details.height, 461);
    }

    // Exactly 0 .tmp files must remain
    let tmp_count = fs::read_dir(&f.cache)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
        .count();
    assert_eq!(tmp_count, 0, "No orphan .tmp files after 16-thread race");

    // Repeat for 2048 preview
    let results_2048 = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(THREAD_COUNT);
        for _ in 0..THREAD_COUNT {
            let b = barrier.clone();
            handles.push(scope.spawn(move || {
                b.wait();
                preview(db, cache, id, 2048).unwrap()
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });

    let canonical_2048 = &results_2048[0].path;
    assert!(canonical_2048.exists());
    for res in &results_2048 {
        assert_eq!(&res.path, canonical_2048);
    }

    let tmp_count_2048 = fs::read_dir(&f.cache)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "tmp"))
        .count();
    assert_eq!(tmp_count_2048, 0, "No orphan .tmp files after 2048 race");
}

// ----------------------------------------------------------------------------
// Challenge 4: Cache Hit Immutability & Modification Rejection
// ----------------------------------------------------------------------------
#[test]
fn challenge_cache_immutability_and_tampering() {
    let f = Fixture::new("cache_immutability");
    let src = fixture_dir().join("flat_red_64.heic");
    let target = f.root.join("tamper_test.heic");
    fs::copy(&src, &target).unwrap();

    let id = f.scan_single();

    // 1. Initial generation (cache miss)
    let p1 = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(!p1.cache_hit);
    let mtime1 = fs::metadata(&p1.path).unwrap().modified().unwrap();

    // 2. Immediate second call (cache hit)
    let p2 = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(p2.cache_hit);
    let mtime2 = fs::metadata(&p2.path).unwrap().modified().unwrap();
    assert_eq!(
        mtime1, mtime2,
        "Thumbnail file must not be rewritten on cache hit"
    );

    // 3. Invalid edge must be rejected cleanly
    let bad_edge = preview(&f.database, &f.cache, id, 1024);
    assert!(bad_edge.is_err(), "Non-standard edge 1024 must return Err");

    let bad_edge_zero = preview(&f.database, &f.cache, id, 0);
    assert!(bad_edge_zero.is_err(), "Edge 0 must return Err");

    // 4. Source file modified on disk (tampering detection)
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(&target, b"tampered bytes that invalidate revision").unwrap();

    let tamper_res = preview(&f.database, &f.cache, id, 512);
    assert!(
        tamper_res.is_err(),
        "Modified source file must be rejected before returning stale cache: {tamper_res:?}"
    );
}

// ----------------------------------------------------------------------------
// Challenge 5: `original()` Contract Validation on Corrupt / Empty HEIC
// ----------------------------------------------------------------------------
#[test]
fn challenge_original_contract_on_adversarial_inputs() {
    let f = Fixture::new("orig_contract");

    // Valid HEIC -> original() must return cached .jpg path, NOT .heic
    let src_valid = fixture_dir().join("flat_red_64.heic");
    let target_valid = f.root.join("valid.heic");
    fs::copy(&src_valid, &target_valid).unwrap();

    // Corrupted HEIC -> original() must fail cleanly
    let src_corrupt = fixture_dir().join("corrupted.heic");
    let target_corrupt = f.root.join("corrupt.heic");
    fs::copy(&src_corrupt, &target_corrupt).unwrap();

    // Zero-byte HEIC -> original() must fail cleanly
    let src_zero = fixture_dir().join("zero_byte.heic");
    let target_zero = f.root.join("zero.heic");
    fs::copy(&src_zero, &target_zero).unwrap();

    scan_folder(&f.root, &f.database, &ScanControl::default(), |_| {}).unwrap();

    let all_photos = catalog::list_photos(
        &f.database,
        &GalleryQuery {
            limit: 200,
            ..Default::default()
        },
    )
    .unwrap()
    .items;

    let valid_id = all_photos
        .iter()
        .find(|p| p.path.ends_with("valid.heic"))
        .unwrap()
        .id;
    let corrupt_id = all_photos
        .iter()
        .find(|p| p.path.ends_with("corrupt.heic"))
        .unwrap()
        .id;
    let zero_id = all_photos
        .iter()
        .find(|p| p.path.ends_with("zero.heic"))
        .unwrap()
        .id;

    // 1. Valid: must return .jpg inside cache dir
    let valid_orig = original(&f.database, &f.cache, valid_id);
    assert!(
        valid_orig.is_ok(),
        "valid_orig must succeed: {valid_orig:?}"
    );
    let path = valid_orig.unwrap();
    assert!(path.starts_with(&f.cache));
    assert!(path.to_string_lossy().ends_with(".jpg"));

    // 2. Corrupt: must return Err cleanly
    let corrupt_orig = original(&f.database, &f.cache, corrupt_id);
    assert!(
        corrupt_orig.is_err(),
        "corrupt_orig must return Err: {corrupt_orig:?}"
    );

    // 3. Zero-byte: must return Err cleanly
    let zero_orig = original(&f.database, &f.cache, zero_id);
    assert!(
        zero_orig.is_err(),
        "zero_orig must return Err: {zero_orig:?}"
    );
}
