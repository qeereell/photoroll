use photobase_core::{
    catalog, scan_folder,
    videos::{self, Details, Query},
    ScanControl,
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
struct Fixture {
    base: PathBuf,
    root: PathBuf,
    db: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "photo-roll-videos-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("Кино");
        fs::create_dir_all(root.join("Внутри")).unwrap();
        let db = base.join("catalog.sqlite");
        Self { base, root, db }
    }
    fn scan(&self) {
        scan_folder(&self.root, &self.db, &ScanControl::default(), |_| {}).unwrap();
    }
    fn list(&self) -> Vec<videos::Video> {
        videos::list(
            &self.db,
            &Query {
                limit: 100,
                ..Default::default()
            },
        )
        .unwrap()
        .items
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
#[test]
fn discovery_separation_overlaps_revision_and_availability() {
    let f = Fixture::new();
    for name in ["a.MP4", "b.Mov", "c.M4v", "Внутри/d.MKV"] {
        fs::write(f.root.join(name), b"synthetic invalid clip").unwrap();
    }
    fs::write(f.root.join("photo.jpg"), b"photo").unwrap();
    f.scan();
    assert_eq!(f.list().len(), 4);
    assert_eq!(
        catalog::list_photos(
            &f.db,
            &catalog::GalleryQuery {
                limit: 100,
                ..Default::default()
            }
        )
        .unwrap()
        .total,
        1
    );
    scan_folder(
        &f.root.join("Внутри"),
        &f.db,
        &ScanControl::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(f.list().len(), 4);
    let video = f
        .list()
        .into_iter()
        .find(|v| v.path.ends_with("a.MP4"))
        .unwrap();
    videos::favorite(&f.db, video.id, true).unwrap();
    videos::save(
        &f.db,
        &video,
        &Details {
            duration_ms: Some(42000),
            ..Default::default()
        },
    )
    .unwrap();
    f.scan();
    let unchanged = videos::get(&f.db, video.id).unwrap();
    assert_eq!(unchanged.content_revision, 1);
    assert!(unchanged.favorite);
    assert_eq!(unchanged.details.unwrap().duration_ms, Some(42000));
    fs::write(&video.path, b"different file size").unwrap();
    assert!(videos::verify(&video).is_err());
    f.scan();
    let changed = videos::get(&f.db, video.id).unwrap();
    assert_eq!(changed.content_revision, 2);
    assert!(changed.favorite);
    assert!(changed.details.is_none());
    assert!(videos::save(&f.db, &video, &Details::default()).is_err());
    fs::remove_file(&changed.path).unwrap();
    let cancel = ScanControl::default();
    cancel.cancel();
    scan_folder(&f.root, &f.db, &cancel, |_| {}).unwrap();
    assert_eq!(f.list().len(), 4);
    f.scan();
    assert_eq!(f.list().len(), 3);
}
#[test]
fn cached_scan_retries_old_poster_failures_without_changing_revision() {
    let f = Fixture::new();
    fs::write(f.root.join("old.MOV"), b"video placeholder").unwrap();
    fs::write(f.root.join("ready.mp4"), b"another video placeholder").unwrap();
    f.scan();
    let all = f.list();
    let old = all.iter().find(|v| v.path.ends_with("old.MOV")).unwrap();
    let ready = all.iter().find(|v| v.path.ends_with("ready.mp4")).unwrap();
    videos::save(&f.db, old, &Details {
        duration_ms: Some(1000),
        poster_issue: Some("Постер недоступен".into()),
        ..Default::default()
    }).unwrap();
    videos::save(&f.db, ready, &Details {duration_ms: Some(2000), ..Default::default()}).unwrap();
    f.scan();
    let roots = catalog::list_roots(&f.db).unwrap();
    let ids = roots.iter().map(|r| r.id).collect::<Vec<_>>();
    let pending = videos::pending(&f.db, &ids, 0, false).unwrap();
    assert_eq!(pending.iter().map(|v| v.id).collect::<Vec<_>>(), vec![old.id]);
    assert_eq!(pending[0].content_revision, 1);
    videos::save(&f.db, &pending[0], &Details {duration_ms: Some(1000), ..Default::default()}).unwrap();
    assert!(videos::pending(&f.db, &ids, 0, false).unwrap().is_empty());
    assert_eq!(videos::get(&f.db, old.id).unwrap().content_revision, 1);
}
#[test]
fn filters_boundaries_dates_literal_search_and_unknown_metadata() {
    let f = Fixture::new();
    for i in 0..7 {
        fs::write(f.root.join(format!("clip_{i}%.mp4")), [1]).unwrap();
    }
    f.scan();
    let all = f.list();
    for (v, ms) in all.iter().zip([
        Some(0),
        Some(59999),
        Some(60000),
        Some(300000),
        Some(300001),
        None,
        Some(70000),
    ]) {
        videos::save(
            &f.db,
            v,
            &Details {
                duration_ms: ms,
                taken_at: ms.map(|_| "2024-06-03T10:00:00Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let query = |duration: &str, size: &str| {
        videos::list(
            &f.db,
            &Query {
                limit: 100,
                duration: duration.into(),
                size: size.into(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    assert_eq!(query("short", "").total, 2);
    assert_eq!(query("medium", "").total, 3);
    assert_eq!(query("long", "").total, 1);
    assert_eq!(query("unknown", "").total, 1);
    let db = rusqlite::Connection::open(&f.db).unwrap();
    db.execute(
        "UPDATE videos SET size_bytes=104857600 WHERE id=?1",
        [all[0].id],
    )
    .unwrap();
    db.execute(
        "UPDATE videos SET size_bytes=1073741824 WHERE id=?1",
        [all[1].id],
    )
    .unwrap();
    db.execute(
        "UPDATE videos SET size_bytes=1073741825 WHERE id=?1",
        [all[2].id],
    )
    .unwrap();
    assert_eq!(query("", "small").total, 4);
    assert_eq!(query("", "medium").total, 2);
    assert_eq!(query("", "large").total, 1);
    let p = videos::list(
        &f.db,
        &Query {
            limit: 2,
            offset: 2,
            search: "%".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.total, 7);
    assert_eq!(p.items.len(), 2);
    let p = query("", "");
    assert_eq!(p.groups.len(), 2);
    assert!(p.groups.last().unwrap().day.is_none());
}
