use photobase_core::{
    catalog::{self, GalleryQuery},
    smart_folders::{self, Change, Reference, Rules},
};
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "photo-roll-smart-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let f = Self(dir.join("catalog.sqlite"));
        catalog::ensure_catalog(&f.0).unwrap();
        Connection::open(f.0.with_file_name("faces.sqlite")).unwrap().execute_batch("CREATE TABLE people(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT,merged_into INTEGER); INSERT INTO people VALUES(1,'Алина',NULL),(2,'Борис',NULL);").unwrap();
        f
    }
    fn rules(&self) -> Rules {
        Rules {
            search: " семейный ".into(),
            favorite_only: false,
            root: None,
            people: vec![],
            people_epoch: None,
            year: None,
            month: None,
            place: None,
            camera: None,
        }
    }
    fn people(&self) -> Rules {
        let mut r = self.rules();
        r.people = vec![Reference {
            id: 1,
            label: "старое имя".into(),
        }];
        r
    }
    fn create(&self, rules: Rules) -> smart_folders::Resolved {
        smart_folders::change(
            &self.0,
            Change::Create {
                name: " Семья ".into(),
                rules,
            },
        )
        .unwrap()
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

#[test]
fn crud_restart_and_optimistic_revision_do_not_touch_photos() {
    let f = Fixture::new();
    let folder = f.create(f.rules()).folder;
    assert_eq!(folder.name, "Семья");
    assert_eq!(folder.rules.search, "семейный");
    assert_eq!(smart_folders::list(&f.0).unwrap()[0].folder.id, folder.id);
    let renamed = smart_folders::change(
        &f.0,
        Change::Rename {
            id: folder.id.clone(),
            revision: 1,
            name: "Отпуск".into(),
        },
    )
    .unwrap()
    .unwrap()
    .folder;
    assert_eq!(renamed.revision, 2);
    assert!(smart_folders::change(
        &f.0,
        Change::Delete {
            id: folder.id.clone(),
            revision: 1
        }
    )
    .is_err());
    let mut rules = renamed.rules;
    rules.year = Some(2026);
    let updated = smart_folders::change(
        &f.0,
        Change::Update {
            id: folder.id.clone(),
            revision: 2,
            rules,
        },
    )
    .unwrap()
    .unwrap()
    .folder;
    assert_eq!(updated.revision, 3);
    smart_folders::change(
        &f.0,
        Change::Delete {
            id: folder.id,
            revision: 3,
        },
    )
    .unwrap();
    assert!(smart_folders::list(&f.0).unwrap().is_empty());
    assert_eq!(
        catalog::list_photos(&f.0, &GalleryQuery::default())
            .unwrap()
            .total,
        0
    );
}

#[test]
fn invalid_rules_names_unknown_versions_and_failed_writes_are_not_successes() {
    let f = Fixture::new();
    let mut empty = f.rules();
    empty.search.clear();
    for rules in [
        empty.clone(),
        Rules {
            month: Some(13),
            ..f.rules()
        },
        Rules {
            month: Some(2),
            ..f.rules()
        },
        Rules {
            people: vec![
                Reference {
                    id: 1,
                    label: "A".into()
                };
                33
            ],
            ..f.rules()
        },
    ] {
        assert!(smart_folders::change(
            &f.0,
            Change::Create {
                name: "X".into(),
                rules
            }
        )
        .is_err());
    }
    for name in [" ".to_owned(), "a".repeat(121), "a\nb".into()] {
        assert!(smart_folders::change(
            &f.0,
            Change::Create {
                name,
                rules: f.rules()
            }
        )
        .is_err());
    }
    assert!(smart_folders::list(&f.0).unwrap().is_empty());
    let folder = f.create(f.rules()).folder;
    let db = Connection::open(&f.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_smart BEFORE UPDATE ON settings BEGIN SELECT RAISE(ABORT,'fixture write failure'); END;").unwrap();
    assert!(smart_folders::change(
        &f.0,
        Change::Rename {
            id: folder.id.clone(),
            revision: 1,
            name: "new".into()
        }
    )
    .is_err());
    assert_eq!(smart_folders::list(&f.0).unwrap()[0].folder.name, "Семья");
    db.execute_batch("DROP TRIGGER fail_smart;").unwrap();
    let mut value = serde_json::to_value(folder).unwrap();
    value["version"] = 2.into();
    db.execute(
        "UPDATE settings SET value=?1 WHERE key LIKE 'smart-folder.v1.%'",
        [value.to_string()],
    )
    .unwrap();
    assert!(smart_folders::list(&f.0).is_err());
    assert!(
        serde_json::from_value::<Rules>(serde_json::json!({"search":"x","surprise":true})).is_err()
    );
    empty.month = None;
}

#[test]
fn rename_person_preserves_id_and_merge_remains_an_explicit_broken_condition() {
    let f = Fixture::new();
    let folder = f.create(f.people()).folder;
    assert_eq!(folder.rules.people[0].label, "Алина");
    let faces = Connection::open(f.0.with_file_name("faces.sqlite")).unwrap();
    faces
        .execute("UPDATE people SET name='Аля' WHERE id=1", [])
        .unwrap();
    let resolved = smart_folders::list(&f.0).unwrap();
    assert_eq!(resolved[0].folder.rules.people[0].id, 1);
    assert_eq!(resolved[0].folder.rules.people[0].label, "Аля");
    assert!(resolved[0].issues.is_empty());
    faces
        .execute("UPDATE people SET merged_into=2 WHERE id=1", [])
        .unwrap();
    assert_eq!(smart_folders::list(&f.0).unwrap()[0].issues.len(), 1);
    let q = GalleryQuery {
        people_epoch: folder.rules.people_epoch,
        person_ids: vec![1],
        ..Default::default()
    };
    assert!(catalog::list_photos(&f.0, &q).is_err());
    assert!(catalog::gallery_groups(&f.0, &q).is_err());
    // Invalid folders can still be renamed or deleted, without removing rules.
    let renamed = smart_folders::change(
        &f.0,
        Change::Rename {
            id: folder.id.clone(),
            revision: 1,
            name: "Проверить".into(),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(renamed.issues.len(), 1);
    smart_folders::change(
        &f.0,
        Change::Delete {
            id: folder.id,
            revision: 2,
        },
    )
    .unwrap();
}

#[test]
fn recreated_faces_cannot_rebind_ids_and_explicit_reselection_can_recover() {
    let f = Fixture::new();
    let folder = f.create(f.people()).folder;
    std::fs::remove_file(f.0.with_file_name("faces.sqlite")).unwrap();
    Connection::open(f.0.with_file_name("faces.sqlite")).unwrap().execute_batch("CREATE TABLE people(id INTEGER PRIMARY KEY,name TEXT,merged_into INTEGER); INSERT INTO people VALUES(1,'Другой человек',NULL);").unwrap();
    assert!(!smart_folders::list(&f.0).unwrap()[0].issues.is_empty());
    let q = GalleryQuery {
        people_epoch: folder.rules.people_epoch.clone(),
        person_ids: vec![1],
        ..Default::default()
    };
    assert!(catalog::list_photos(&f.0, &q).is_err());
    assert!(smart_folders::change(
        &f.0,
        Change::Update {
            id: folder.id.clone(),
            revision: 1,
            rules: folder.rules.clone()
        }
    )
    .is_err());
    let mut selected = folder.rules;
    selected.people_epoch = None;
    let recovered = smart_folders::change(
        &f.0,
        Change::Update {
            id: folder.id,
            revision: 1,
            rules: selected,
        },
    )
    .unwrap()
    .unwrap();
    assert!(recovered.issues.is_empty());
    assert_ne!(recovered.folder.rules.people_epoch, q.people_epoch);
    assert_eq!(recovered.folder.rules.people[0].label, "Другой человек");
}

#[test]
fn reused_source_id_is_blocked_but_absent_metadata_is_an_empty_match() {
    let f = Fixture::new();
    let db = Connection::open(&f.0).unwrap();
    db.execute("INSERT INTO roots VALUES(1,'original')", [])
        .unwrap();
    let mut r = f.rules();
    r.root = Some(Reference {
        id: 1,
        label: "original".into(),
    });
    r.place = Some(Reference {
        id: 524901,
        label: "Москва".into(),
    });
    r.camera = Some("Canon R6".into());
    let folder = f.create(r).folder;
    assert!(smart_folders::list(&f.0).unwrap()[0].issues.is_empty());
    db.execute("UPDATE roots SET path='another' WHERE id=1", [])
        .unwrap();
    assert!(!smart_folders::list(&f.0).unwrap()[0].issues.is_empty());
    let q = GalleryQuery {
        root_id: Some(1),
        root_path: Some("original".into()),
        ..Default::default()
    };
    assert!(catalog::list_photos(&f.0, &q).is_err());
    assert!(catalog::gallery_groups(&f.0, &q).is_err());
    assert_eq!(folder.rules.place.unwrap().id, 524901);
}

#[test]
fn saved_query_tracks_real_metadata_writer_and_local_geocoding() {
    let f = Fixture::new();
    let db = Connection::open(&f.0).unwrap();
    db.execute_batch("INSERT INTO roots VALUES(1,'fixture'); INSERT INTO scans VALUES(1,1,0,0,'completed'); INSERT INTO photos(id,path,size_bytes,modified_ns) VALUES(1,'fixture.jpg',100,'123'); INSERT INTO root_files VALUES(1,1,1,1);").unwrap();
    let photo = catalog::get_photo(&f.0, 1).unwrap();
    let mut details = catalog::PhotoDetails {
        width: 640,
        height: 420,
        taken_at: Some("2026-11-09T12:00:00".into()),
        make: Some("Canon".into()),
        model: Some("R6".into()),
        latitude: Some(43.585),
        longitude: Some(39.7203),
        orientation: 1,
    };
    assert!(catalog::save_details(&f.0, &photo, &details).unwrap());
    let place: i64 = db
        .query_row(
            "SELECT place_id FROM photo_gallery WHERE photo_id=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut rules = f.rules();
    rules.search.clear();
    rules.camera = Some("Canon R6".into());
    rules.place = Some(Reference {
        id: place,
        label: "Sochi".into(),
    });
    rules.year = Some(2026);
    rules.month = Some(11);
    let folder = f.create(rules).folder;
    let r = &folder.rules;
    let q = GalleryQuery {
        limit: 100,
        camera: r.camera.clone(),
        place_id: r.place.as_ref().map(|p| p.id),
        year: r.year,
        month: r.month,
        ..Default::default()
    };
    assert_eq!(catalog::list_photos(&f.0, &q).unwrap().total, 1);
    details.model = Some("Other".into());
    assert!(catalog::save_details(&f.0, &photo, &details).unwrap());
    assert_eq!(catalog::list_photos(&f.0, &q).unwrap().total, 0);
    details.model = Some("R6".into());
    assert!(catalog::save_details(&f.0, &photo, &details).unwrap());
    assert_eq!(catalog::list_photos(&f.0, &q).unwrap().total, 1);
    details.latitude = None;
    details.longitude = None;
    assert!(catalog::save_details(&f.0, &photo, &details).unwrap());
    assert_eq!(catalog::list_photos(&f.0, &q).unwrap().total, 0);
    assert_eq!(
        smart_folders::list(&f.0).unwrap()[0].folder.rules,
        folder.rules
    );
}
