use photobase_core::{
    catalog::{self, GalleryQuery, PhotoItem},
    stacks::{self, Change, Feature},
};
use rusqlite::{params, Connection};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "photo-roll-stacks-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        let f = Self(path.join("catalog.sqlite"));
        catalog::ensure_catalog(&f.0).unwrap();
        f.db().execute_batch("INSERT INTO roots VALUES(1,'fixture'); INSERT INTO scans(id,root_id,started_ms,status) VALUES(1,1,0,'completed');").unwrap();
        f
    }
    fn db(&self) -> Connection {
        stacks::open(&self.0).unwrap()
    }
    fn photo(&self, id: i64, date: Option<&str>) -> PhotoItem {
        let db = self.db();
        db.execute(
            "INSERT INTO photos(id,path,size_bytes,modified_ns) VALUES(?1,?2,100,'123')",
            params![id, format!("fixture-{id}.jpg")],
        )
        .unwrap();
        db.execute("INSERT INTO root_files VALUES(1,?1,1,1)", [id])
            .unwrap();
        db.execute(
            "INSERT INTO photo_details VALUES(?1,1,512,384,?2,NULL,'Camera',NULL,NULL,1)",
            params![id, date],
        )
        .unwrap();
        catalog::get_photo(&self.0, id).unwrap()
    }
    fn record(&self, id: i64, date: Option<&str>, value: u8, quality: f64) -> PhotoItem {
        let p = self.photo(id, date);
        stacks::record(
            &self.0,
            &p,
            &Feature {
                hash: 42,
                pixels: vec![value; 768],
                quality,
                aspect: 4. / 3.,
            },
        )
        .unwrap();
        p
    }
    fn list(&self) -> catalog::PhotoPage {
        catalog::list_photos(
            &self.0,
            &GalleryQuery {
                limit: 200,
                group_similar: true,
                ..Default::default()
            },
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}
#[test]
fn time_visual_unknown_day_span_and_complete_link_are_all_required() {
    let f = Fixture::new();
    for (id, t, v) in [
        (1, "2026-01-01T12:00:00", 100),
        (2, "2026-01-01T12:00:02", 108),
        (3, "2026-01-01T12:00:02", 210),
        (4, "2026-01-02T12:00:00", 100),
    ] {
        f.record(id, Some(t), v, 0.);
    }
    f.record(5, None, 100, 0.);
    let p = f.list();
    assert_eq!(p.total, 5);
    assert_eq!(p.items.len(), 4);
    assert_eq!(p.items.iter().filter(|p| p.stack.is_some()).count(), 1);
    let chain = Fixture::new();
    for i in 0..6 {
        chain.record(
            i + 1,
            Some(&format!("2026-01-01T12:00:{:02}", i * 3)),
            100,
            0.,
        );
    }
    assert_eq!(chain.list().items.len(), 2); // 0..9s, 12..15s; not a 15s chain
    let drift = Fixture::new();
    for (id, v) in [(1, 100), (2, 110), (3, 120)] {
        drift.record(id, Some(&format!("2026-01-01T12:00:{id:02}")), v, 0.);
    }
    assert_eq!(drift.list().items.len(), 2); // 100~115,115~130,100 !~130
    let midnight = Fixture::new();
    midnight.record(1, Some("2026-01-01T23:59:59"), 100, 0.);
    midnight.record(2, Some("2026-01-02T00:00:00"), 100, 0.);
    assert_eq!(midnight.list().items.len(), 2);
}
#[test]
fn manual_cover_filter_hidden_match_exclusions_revision_and_unavailable() {
    let f = Fixture::new();
    let p = f.record(1, Some("2026-01-01T12:00:00"), 100, 1.);
    f.record(2, Some("2026-01-01T12:00:01"), 100, 3.);
    f.record(3, Some("2026-01-01T12:00:02"), 100, 2.);
    let page = f.list();
    assert_eq!(page.items[0].id, 2);
    let stack = page.items[0].stack.as_ref().unwrap().id;
    stacks::change(
        &f.0,
        &Change {
            action: "cover".into(),
            stack_id: stack,
            photo_id: Some(1),
        },
    )
    .unwrap();
    assert_eq!(f.list().items[0].id, 1);
    catalog::set_favorite(&f.0, 3, true).unwrap();
    let filtered = catalog::list_photos(
        &f.0,
        &GalleryQuery {
            favorite_only: true,
            group_similar: true,
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.items[0].id, 3);
    let info = filtered.items[0].stack.as_ref().unwrap();
    assert_eq!((info.matching, info.total, info.cover_id), (1, 3, 1));
    assert_eq!(f.list().items[0].id, 1);
    let groups = catalog::gallery_groups(
        &f.0,
        &GalleryQuery {
            group_similar: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((groups[0].count, groups[0].originals), (1, Some(3)));
    assert!(!stacks::record(
        &f.0,
        &p,
        &Feature {
            hash: 42,
            pixels: vec![100; 768],
            quality: 99.,
            aspect: 4. / 3.
        }
    )
    .unwrap());
    assert_eq!(f.list().items[0].id, 1); // incremental recomputation keeps manual cover
    f.db()
        .execute("UPDATE root_files SET available=0 WHERE photo_id=1", [])
        .unwrap();
    assert_eq!(f.list().items[0].id, 2);
    f.db()
        .execute("UPDATE root_files SET available=1 WHERE photo_id=1", [])
        .unwrap();
    assert_eq!(f.list().items[0].id, 1);
    stacks::change(
        &f.0,
        &Change {
            action: "exclude".into(),
            stack_id: stack,
            photo_id: Some(3),
        },
    )
    .unwrap();
    assert_eq!(f.list().items.len(), 2);
    f.db()
        .execute("UPDATE photos SET content_revision=2 WHERE id=3", [])
        .unwrap();
    f.db()
        .execute(
            "UPDATE photo_details SET content_revision=2 WHERE photo_id=3",
            [],
        )
        .unwrap();
    let p = catalog::get_photo(&f.0, 3).unwrap();
    stacks::record(
        &f.0,
        &p,
        &Feature {
            hash: 42,
            pixels: vec![100; 768],
            quality: 9.,
            aspect: 4. / 3.,
        },
    )
    .unwrap();
    assert_eq!(f.list().items.len(), 2);
    stacks::change(
        &f.0,
        &Change {
            action: "dissolve".into(),
            stack_id: stack,
            photo_id: None,
        },
    )
    .unwrap();
    assert_eq!(f.list().items.len(), 3);
    f.db().execute_batch("UPDATE photos SET content_revision=content_revision+1;UPDATE photo_details SET content_revision=(SELECT content_revision FROM photos WHERE id=photo_id);").unwrap();
    for id in 1..=3 {
        let p = catalog::get_photo(&f.0, id).unwrap();
        stacks::record(
            &f.0,
            &p,
            &Feature {
                hash: 42,
                pixels: vec![100; 768],
                quality: 9.,
                aspect: 4. / 3.,
            },
        )
        .unwrap();
    }
    assert_eq!(f.list().items.len(), 3);
}
#[test]
fn page_boundaries_neighbors_overlap_and_member_cap() {
    let f = Fixture::new();
    for id in 1..=205 {
        let day = 1 + (id / 70);
        f.record(
            id,
            Some(&format!("2026-01-{day:02}T12:00:{:02}", id % 2)),
            100,
            id as f64,
        );
    }
    let all = catalog::list_photos(
        &f.0,
        &GalleryQuery {
            limit: 200,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(all.total, 205);
    f.db().execute_batch("INSERT INTO roots VALUES(2,'overlap');INSERT INTO root_files SELECT 2,photo_id,seen_scan_id,available FROM root_files WHERE root_id=1;").unwrap();
    assert_eq!(f.list().total, 205);
    let page = f.list();
    assert_eq!(
        page.items
            .iter()
            .map(|p| p.stack.as_ref().map_or(1, |s| s.total))
            .sum::<u64>(),
        205
    );
    assert!(page
        .items
        .iter()
        .all(|p| p.stack.as_ref().is_none_or(|s| s.total <= 64)));
    let q = GalleryQuery {
        limit: 1,
        group_similar: true,
        ..Default::default()
    };
    let first = catalog::list_photos(&f.0, &q).unwrap();
    let second = catalog::list_photos(&f.0, &GalleryQuery { offset: 1, ..q }).unwrap();
    assert_ne!(first.items[0].id, second.items[0].id);
    let stack = first.items[0].stack.as_ref().unwrap();
    let members = catalog::list_photos(
        &f.0,
        &GalleryQuery {
            stack_id: Some(stack.id),
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    for (i, p) in members.items.iter().enumerate() {
        let n = catalog::photo_neighbors(
            &f.0,
            p.id,
            &GalleryQuery {
                stack_id: Some(stack.id),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(n.next.map(|p| p.id), members.items.get(i + 1).map(|p| p.id));
    }
}
#[test]
fn migration_v3_snapshots_without_changing_library() {
    let f = Fixture::new();
    f.photo(1, Some("2026-01-01T12:00:00"));
    catalog::set_favorite(&f.0, 1, true).unwrap();
    catalog::set_setting(&f.0, "accent", "kept").unwrap();
    f.db().execute_batch("DROP INDEX gallery_burst_time;DROP TRIGGER burst_revision;DROP TRIGGER burst_date;DROP TABLE burst_members;DROP TABLE burst_features;DROP TABLE burst_exclusions;DROP TABLE burst_cover_choices;DROP TABLE bursts;PRAGMA user_version=3;").unwrap();
    catalog::ensure_catalog(&f.0).unwrap();
    let backup = f.0.with_file_name("catalog.sqlite.before-stacks-v3.sqlite");
    assert_eq!(
        Connection::open(&backup)
            .unwrap()
            .pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        3
    );
    assert!(catalog::get_photo(&f.0, 1).unwrap().favorite);
    assert_eq!(
        catalog::setting(&f.0, "accent").unwrap().as_deref(),
        Some("kept")
    );
    let bytes = std::fs::read(&backup).unwrap();
    catalog::ensure_catalog(&f.0).unwrap();
    assert_eq!(bytes, std::fs::read(&backup).unwrap());
}

#[test]
fn manual_decisions_survive_disposable_feature_and_membership_rebuilds() {
    let f = Fixture::new();
    for id in 1..=3 {
        f.record(id, Some("2026-01-01T12:00:00"), 100, 4. - id as f64);
    }
    let original = f.list().items[0].stack.as_ref().unwrap().id;
    stacks::change(
        &f.0,
        &Change {
            action: "cover".into(),
            stack_id: original,
            photo_id: Some(2),
        },
    )
    .unwrap();
    stacks::change(
        &f.0,
        &Change {
            action: "exclude".into(),
            stack_id: original,
            photo_id: Some(3),
        },
    )
    .unwrap();
    for clear_members in [false, true] {
        f.db().execute("DELETE FROM burst_features", []).unwrap();
        if clear_members {
            f.db().execute("DELETE FROM burst_members", []).unwrap();
        }
        for id in 1..=3 {
            let p = catalog::get_photo(&f.0, id).unwrap();
            stacks::record(
                &f.0,
                &p,
                &Feature {
                    hash: 42,
                    pixels: vec![100; 768],
                    quality: 4. - id as f64,
                    aspect: 4. / 3.,
                },
            )
            .unwrap();
        }
        let page = f.list();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items.iter().find(|p| p.stack.is_some()).unwrap().id, 2);
        assert!(page.items.iter().any(|p| p.id == 3 && p.stack.is_none()));
    }
}
