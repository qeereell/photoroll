//! Optional real-model regression, kept separate from tests that need no downloaded assets.
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, ScanControl,
};
use photobase_faces::{
    queue::{Assets, Queue, Status},
    store::FaceStore,
    PIPELINE_KEY,
};
use std::{
    fs,
    path::PathBuf,
    sync::{atomic::AtomicUsize, Arc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn done(queue: &Queue) -> Status {
    let start = Instant::now();
    loop {
        let state = queue.status();
        if !state.active() {
            assert_eq!(state.status, "completed", "{state:?}");
            return state;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
    }
}
#[test]
#[ignore = "Requires prepared official runtime/models in target/release/face-assets"]
fn real_models_reanalyze_new_changed_and_pipeline_invalidated_photos_and_cache_empty_results() {
    let base = std::env::temp_dir().join(format!(
        "photobase-real-queue-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(base.join("originals")).unwrap();
    fs::create_dir_all(base.join("data")).unwrap();
    let root = base.join("originals");
    let data = base.join("data");
    let database = data.join("catalog.sqlite");
    let first = root.join("empty.jpg");
    image::RgbImage::from_pixel(64, 64, image::Rgb([120, 120, 120]))
        .save(&first)
        .unwrap();
    let scan = || scan_folder(&root, &database, &ScanControl::default(), |_| {}).unwrap();
    scan();
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/release/face-assets")
        .canonicalize()
        .unwrap();
    let queue = Queue::new(
        database.clone(),
        data.clone(),
        Assets::discover(assets),
        Arc::new(AtomicUsize::new(0)),
    )
    .unwrap();
    let bytes = fs::read(&first).unwrap();
    queue.start().unwrap();
    let state = done(&queue);
    assert_eq!((state.analyzed, state.cached, state.faces), (1, 0, 0));
    assert_eq!(bytes, fs::read(&first).unwrap());
    queue.start().unwrap();
    assert_eq!(done(&queue).cached, 1);
    image::RgbImage::from_pixel(96, 80, image::Rgb([80, 80, 80]))
        .save(&first)
        .unwrap();
    scan();
    queue.start().unwrap();
    let state = done(&queue);
    assert_eq!((state.analyzed, state.cached), (1, 0));
    image::RgbImage::from_pixel(72, 72, image::Rgb([60, 60, 60]))
        .save(root.join("new.jpg"))
        .unwrap();
    scan();
    queue.start().unwrap();
    let state = done(&queue);
    assert_eq!((state.analyzed, state.cached), (1, 1));
    let photo = catalog::list_photos(
        &database,
        &GalleryQuery {
            limit: 1,
            ..Default::default()
        },
    )
    .unwrap()
    .items
    .remove(0);
    let mut store = FaceStore::open(&data.join("faces.sqlite")).unwrap();
    let analysis = store.load(&photo, PIPELINE_KEY).unwrap().unwrap();
    store.save(&photo, "old-pipeline", &analysis).unwrap();
    drop(store);
    queue.start().unwrap();
    let state = done(&queue);
    assert_eq!((state.analyzed, state.cached, state.errors), (1, 1, 0));
    queue.shutdown();
    drop(queue);
    let absolute = base.canonicalize().unwrap();
    assert!(absolute.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    fs::remove_dir_all(absolute).unwrap();
}
