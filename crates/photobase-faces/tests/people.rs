use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, ScanControl,
};
use photobase_faces::{
    people::{render_face, Change, FaceQuery, PeopleStore, DEFAULT_GROUP_THRESHOLD},
    store::FaceStore,
    Analysis, AnalyzedFace, Face,
};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
    db: PathBuf,
    faces: PathBuf,
    photo: catalog::PhotoItem,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "people-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(root.join("originals")).unwrap();
        let mut image = image::RgbImage::new(400, 200);
        for (x, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = if x < 200 {
                image::Rgb([245, 15, 20])
            } else {
                image::Rgb([10, 20, 240])
            };
        }
        image.save(root.join("originals/group.jpg")).unwrap();
        let db = root.join("catalog.sqlite");
        let faces = root.join("faces.sqlite");
        scan_folder(
            &root.join("originals"),
            &db,
            &ScanControl::default(),
            |_| {},
        )
        .unwrap();
        let photo = catalog::list_photos(
            &db,
            &GalleryQuery {
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .items
        .remove(0);
        let mut f = Self {
            root,
            db,
            faces,
            photo,
        };
        f.save(&[20., 250.], "v1");
        f
    }
    fn save(&mut self, x: &[f32], pipeline: &str) {
        let analysis = Analysis {
            width: 400,
            height: 200,
            detection_ms: 1.,
            recognition_ms: 1.,
            faces: x
                .iter()
                .map(|x| AnalyzedFace {
                    face: Face {
                        bounds: [*x, 40., 80., 80.],
                        landmarks: [[1., 1.]; 5],
                        detector_score: 0.99,
                    },
                    embedding: Some(photobase_faces::normalize(&[1.; 128]).unwrap()),
                    review_reason: None,
                })
                .collect(),
        };
        FaceStore::open(&self.faces)
            .unwrap()
            .save_current(&self.db, &self.photo, pipeline, &analysis)
            .unwrap();
    }
    fn store(&self) -> PeopleStore {
        PeopleStore::open(&self.faces, &self.db).unwrap()
    }
    fn query(mode: &str, person: Option<i64>) -> FaceQuery {
        FaceQuery {
            mode: mode.into(),
            person_id: person,
            limit: 100,
            ..Default::default()
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let root = self.root.canonicalize().unwrap();
        assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn all_positive_samples_negatives_corrections_and_merge_change_fresh_profile() {
    let mut f = Fixture::new();
    f.save(&[1., 40., 80., 120., 160., 200., 240., 280.], "v1");
    let mut s = f.store();
    let ids: Vec<_> = s
        .faces(&Fixture::query("unknown", None))
        .unwrap()
        .items
        .into_iter()
        .map(|f| f.id)
        .collect();
    let db = rusqlite::Connection::open(&f.faces).unwrap();
    let vector = |x: f32, y: f32| {
        let mut v = [0f32; 128];
        v[0] = x;
        v[1] = y;
        photobase_faces::normalize(&v)
            .unwrap()
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    for (i, (x, y)) in [
        (1., 0.),
        (1., 0.),
        (1., 0.),
        (0., 1.),
        (0.5, 0.866),
        (0.4, 0.916),
        (0.41, 0.912),
        (-1., 0.),
    ]
    .into_iter()
    .enumerate()
    {
        db.execute(
            "UPDATE face_vectors SET embedding=?1 WHERE ordinal=?2",
            rusqlite::params![vector(x, y), i as i64],
        )
        .unwrap();
    }
    let a = s
        .change(Change::Create {
            name: "A".into(),
            face_id: Some(ids[0]),
        })
        .unwrap()
        .unwrap();
    for id in &ids[1..3] {
        s.change(Change::Decide {
            face_id: *id,
            person_id: a,
            decision: "confirmed".into(),
        })
        .unwrap();
    }
    let before = s.suggestions(a, 0).unwrap();
    assert_eq!(before.reference_count, 3);
    let score = |p: &photobase_faces::people::Suggestions, id| {
        p.items.iter().find(|f| f.id == id).unwrap().score.unwrap()
    };
    let first = score(&before, ids[4]);
    s.change(Change::Decide {
        face_id: ids[3],
        person_id: a,
        decision: "confirmed".into(),
    })
    .unwrap();
    let after = s.suggestions(a, 0).unwrap();
    assert_eq!(after.reference_count, 4);
    assert!(score(&after, ids[4]) > first + 0.2);
    assert!(!after.items.iter().any(|f| f.id == ids[7]));
    assert!(s
        .suggestions_with_options(a, 0, true)
        .unwrap()
        .items
        .iter()
        .any(|f| f.id == ids[7]));
    s.change(Change::Decide {
        face_id: ids[5],
        person_id: a,
        decision: "rejected".into(),
    })
    .unwrap();
    let rejected = s.suggestions(a, 0).unwrap();
    assert_eq!(rejected.negative_count, 1);
    assert!(!rejected.items.iter().any(|f| f.id == ids[6])); // A different anchor is now suppressed too.
    let b = s
        .change(Change::Create {
            name: "B".into(),
            face_id: None,
        })
        .unwrap()
        .unwrap();
    s.change(Change::Correct {
        face_id: ids[3],
        source: a,
        target: Some(b),
        name: None,
    })
    .unwrap();
    assert_eq!(s.suggestions(a, 0).unwrap().reference_count, 3);
    assert_eq!(s.suggestions(b, 0).unwrap().reference_count, 1);
    s.change(Change::Merge {
        source: b,
        target: a,
    })
    .unwrap();
    assert_eq!(s.suggestions(a, 0).unwrap().reference_count, 4);
    s.change(Change::Remove { face_id: ids[3] }).unwrap();
    assert_eq!(s.suggestions(a, 0).unwrap().reference_count, 3);
    // Pipeline invalidation changes references rather than serving a cached old profile.
    drop(s);
    f.save(&[1., 40., 80., 120., 160., 200., 240., 280.], "v2");
    assert_eq!(
        f.store().suggestions(a, 0).unwrap().pipeline.as_deref(),
        Some("v2")
    );
}

#[test]
fn correction_is_atomic_false_detections_survive_restart_and_require_geometry_review() {
    let mut f = Fixture::new();
    let mut s = f.store();
    let ids: Vec<_> = s
        .faces(&Fixture::query("unknown", None))
        .unwrap()
        .items
        .into_iter()
        .map(|f| f.id)
        .collect();
    let a = s
        .change(Change::Create {
            name: "A".into(),
            face_id: Some(ids[0]),
        })
        .unwrap()
        .unwrap();
    assert!(s
        .change(Change::Correct {
            face_id: ids[1],
            source: a,
            target: Some(999999),
            name: None
        })
        .is_err());
    assert_eq!(
        s.faces(&Fixture::query("rejected", Some(a))).unwrap().total,
        0
    );
    assert!(s
        .change(Change::Correct {
            face_id: ids[1],
            source: a,
            target: None,
            name: Some(" ".into())
        })
        .is_err());
    assert_eq!(s.people(0, 48, "").unwrap().total, 1);
    let b = s
        .change(Change::Correct {
            face_id: ids[1],
            source: a,
            target: None,
            name: Some("B".into()),
        })
        .unwrap()
        .unwrap();
    assert_eq!(s.face(ids[1]).unwrap().person_id, Some(b));
    assert_eq!(
        s.faces(&Fixture::query("rejected", Some(a))).unwrap().total,
        1
    );
    // A stale dialog cannot take a freshly assigned face from another person.
    assert!(s
        .change(Change::Correct {
            face_id: ids[1],
            source: a,
            target: None,
            name: None
        })
        .is_err());
    s.change(Change::NotFace {
        face_id: ids[0],
        value: true,
    })
    .unwrap();
    drop(s);
    f.save(&[20., 250.], "v2");
    let mut s = f.store();
    assert!(s.face(ids[0]).unwrap().not_face);
    assert_eq!(s.person(a).unwrap().photo_count, 0);
    assert_eq!(s.person(a).unwrap().portrait_face, None);
    assert_eq!(s.faces(&Fixture::query("not_face", None)).unwrap().total, 1);
    assert_eq!(s.summary().unwrap().unknown, 0);
    assert!(s
        .suggestions_with_options(a, 0, true)
        .unwrap()
        .items
        .is_empty());
    s.change(Change::NotFace {
        face_id: ids[0],
        value: false,
    })
    .unwrap();
    assert_eq!(s.summary().unwrap().unknown, 1);
    // Reaffirming identity clears a prior detector flag explicitly.
    s.change(Change::Decide {
        face_id: ids[0],
        person_id: a,
        decision: "confirmed".into(),
    })
    .unwrap();
    assert!(!s.face(ids[0]).unwrap().not_face);
    s.change(Change::NotFace {
        face_id: ids[0],
        value: true,
    })
    .unwrap();
    drop(s);
    f.save(&[21., 250.], "v3");
    let mut s = f.store();
    let review = s.faces(&Fixture::query("review", None)).unwrap();
    assert!(review.items.iter().any(|f| f.id == ids[0]));
    let new = s.faces(&Fixture::query("unknown", None)).unwrap().items[0].id;
    s.change(Change::Relink {
        old_face: ids[0],
        new_face: new,
    })
    .unwrap();
    assert!(s.face(new).unwrap().not_face);
}

#[test]
fn schema_two_backup_preserves_manual_people_and_decisions() {
    let f = Fixture::new();
    let mut s = f.store();
    let id = s.faces(&Fixture::query("unknown", None)).unwrap().items[0].id;
    let person = s
        .change(Change::Create {
            name: "Сохранённое имя".into(),
            face_id: Some(id),
        })
        .unwrap()
        .unwrap();
    drop(s);
    let db = rusqlite::Connection::open(&f.faces).unwrap();
    db.execute_batch("ALTER TABLE face_anchors DROP COLUMN not_face; PRAGMA user_version=2;")
        .unwrap();
    drop(db);
    let s = f.store();
    assert_eq!(s.person(person).unwrap().name, "Сохранённое имя");
    assert_eq!(s.face(id).unwrap().person_id, Some(person));
    let backup =
        rusqlite::Connection::open(format!("{}.before-refinement-v2.sqlite", f.faces.display()))
            .unwrap();
    assert_eq!(
        backup
            .pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        2
    );
    assert_eq!(
        backup
            .query_row::<i64, _, _>(
                "SELECT person_id FROM face_anchors WHERE id=?1",
                [id],
                |r| r.get(0)
            )
            .unwrap(),
        person
    );
}
#[test]
fn durable_assignments_reorder_pipeline_revision_and_explicit_relink() {
    let mut f = Fixture::new();
    let mut s = f.store();
    let faces = s.faces(&Fixture::query("unknown", None)).unwrap().items;
    let first = faces[0].id;
    let second = faces[1].id;
    let person = s
        .change(Change::Create {
            name: "Кирилл".into(),
            face_id: Some(first),
        })
        .unwrap()
        .unwrap();
    s.change(Change::Decide {
        face_id: second,
        person_id: person,
        decision: "rejected".into(),
    })
    .unwrap();
    drop(s);
    f.save(&[250., 20.], "new-pipeline");
    let s = f.store();
    assert_eq!(s.face(first).unwrap().person_id, Some(person));
    assert_eq!(s.face(first).unwrap().bounds[0], 20.);
    assert_eq!(
        s.faces(&Fixture::query("rejected", Some(person)))
            .unwrap()
            .items[0]
            .id,
        second
    );
    drop(s);
    f.save(&[249., 21.], "v3");
    let mut s = f.store();
    assert_eq!(s.people(0, 48, "").unwrap().items[0].photo_count, 0);
    assert_eq!(
        s.faces(&Fixture::query("review", Some(person)))
            .unwrap()
            .total,
        2
    );
    assert!(s.suggestions(person, 0).unwrap().items.is_empty());
    let new = s.faces(&Fixture::query("unknown", None)).unwrap().items;
    let fresh = new.iter().find(|n| n.bounds[0] == 21.).unwrap().id;
    s.change(Change::Relink {
        old_face: first,
        new_face: fresh,
    })
    .unwrap();
    assert_eq!(s.face(fresh).unwrap().person_id, Some(person));
    assert_eq!(s.people(0, 48, "").unwrap().items[0].photo_count, 1);
    let right = new.iter().find(|n| n.bounds[0] == 249.).unwrap().id;
    s.change(Change::Relink {
        old_face: second,
        new_face: right,
    })
    .unwrap();
    assert_eq!(
        s.faces(&Fixture::query("rejected", Some(person)))
            .unwrap()
            .items[0]
            .id,
        right
    );
    assert_eq!(
        s.faces(&Fixture::query("review", Some(person)))
            .unwrap()
            .total,
        0
    );
    s.change(Change::Rename {
        person_id: person,
        name: "Новое имя".into(),
    })
    .unwrap();
    drop(s);
    // Simulate a catalog revision change: ordinal 0 must not inherit a name.
    let db = rusqlite::Connection::open(&f.db).unwrap();
    db.execute("UPDATE photos SET content_revision=2", [])
        .unwrap();
    drop(db);
    f.photo.content_revision = 2;
    f.save(&[21., 249.], "v3");
    let s = f.store();
    assert_eq!(s.people(0, 48, "новое").unwrap().items[0].id, person);
    assert_eq!(s.faces(&Fixture::query("unknown", None)).unwrap().total, 2);
    assert_eq!(
        s.faces(&Fixture::query("review", Some(person)))
            .unwrap()
            .total,
        2
    );
}
#[test]
fn merge_deduplicates_photos_portrait_and_move_are_transactional() {
    let f = Fixture::new();
    let mut s = f.store();
    let faces = s.faces(&Fixture::query("unknown", None)).unwrap().items;
    let a = s
        .change(Change::Create {
            name: "А".into(),
            face_id: Some(faces[0].id),
        })
        .unwrap()
        .unwrap();
    let b = s
        .change(Change::Create {
            name: "Б".into(),
            face_id: Some(faces[1].id),
        })
        .unwrap()
        .unwrap();
    let crop = [0., 0., 0.5, 1.];
    let path = render_face(&s, &f.db, &f.root.join("cache"), faces[0].id, Some(crop)).unwrap();
    s.portrait(a, faces[0].id, crop, &path).unwrap();
    assert!(s.portrait(b, faces[0].id, crop, &path).is_err());
    s.change(Change::Merge {
        source: a,
        target: b,
    })
    .unwrap();
    let p = s.people(0, 48, "").unwrap();
    assert_eq!(p.total, 1);
    assert_eq!(p.items[0].id, b);
    assert_eq!(p.items[0].photo_count, 1);
    let page = catalog::list_photos(
        &f.db,
        &GalleryQuery {
            person_id: Some(b),
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items.len(), 1);
    let neighbors = catalog::photo_neighbors(
        &f.db,
        f.photo.id,
        &GalleryQuery {
            person_id: Some(b),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(neighbors.next.is_none() && neighbors.previous.is_none());
    s.change(Change::Remove {
        face_id: faces[1].id,
    })
    .unwrap();
    assert!(s.people(0, 48, "").unwrap().items[0]
        .portrait_face
        .is_none());
    assert_eq!(s.people(0, 48, "").unwrap().items[0].photo_count, 1);
    s.change(Change::Decide {
        face_id: faces[1].id,
        person_id: b,
        decision: "unsure".into(),
    })
    .unwrap();
    drop(s);
    let s = f.store();
    assert_eq!(
        s.faces(&Fixture::query("unsure", Some(b))).unwrap().total,
        1
    );
    assert_eq!(
        s.faces(&Fixture::query("rejected", Some(b))).unwrap().total,
        0
    );
    assert_eq!(s.suggestions(b, 0).unwrap().items.len(), 0);
    // Saved crop remains accessible after source disappears.
    let bytes = std::fs::read(&path).unwrap();
    std::fs::rename(&f.photo.path, f.root.join("offline.bin")).unwrap();
    assert_eq!(
        render_face(&s, &f.db, &f.root.join("cache"), faces[0].id, Some(crop)).unwrap(),
        path
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}
#[test]
fn oriented_group_crop_uses_analysis_dimensions_and_preserves_original() {
    let mut f = Fixture::new();
    // EXIF orientation 6 rotates a 400x200 red/blue image into a 200x400 image.
    let original = std::fs::read(&f.photo.path).unwrap();
    let mut exif = vec![0xff, 0xe1, 0, 34];
    exif.extend_from_slice(
        b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0",
    );
    let mut bytes = original[..2].to_vec();
    bytes.extend(exif);
    bytes.extend_from_slice(&original[2..]);
    std::fs::write(&f.photo.path, &bytes).unwrap();
    scan_folder(
        &f.root.join("originals"),
        &f.db,
        &ScanControl::default(),
        |_| {},
    )
    .unwrap();
    f.photo = catalog::get_photo(&f.db, f.photo.id).unwrap();
    let preview = photobase_media::preview(&f.db, &f.root.join("cache"), f.photo.id, 2048).unwrap();
    assert_eq!((preview.details.width, preview.details.height), (200, 400));
    let analysis = Analysis {
        width: 100,
        height: 200,
        detection_ms: 0.,
        recognition_ms: 0.,
        faces: vec![AnalyzedFace {
            face: Face {
                bounds: [10., 10., 60., 60.],
                landmarks: [[1., 1.]; 5],
                detector_score: 0.99,
            },
            embedding: None,
            review_reason: None,
        }],
    };
    FaceStore::open(&f.faces)
        .unwrap()
        .save(&f.photo, "oriented", &analysis)
        .unwrap();
    let s = f.store();
    let face = s
        .faces(&Fixture::query("unknown", None))
        .unwrap()
        .items
        .remove(0);
    let top = render_face(
        &s,
        &f.db,
        &f.root.join("cache"),
        face.id,
        Some([0., 0., 1., 0.5]),
    )
    .unwrap();
    let image = image::open(top).unwrap().to_rgb8();
    let pixel = image.get_pixel(128, 128);
    assert!(pixel[0] > 200 && pixel[2] < 50, "{pixel:?}");
    assert_eq!(std::fs::read(&f.photo.path).unwrap(), bytes);
}

#[test]
fn concurrent_manual_decision_and_reanalysis_never_cross_face_ids() {
    let mut fixture = Fixture::new();
    let mut people = fixture.store();
    let unknown = people
        .faces(&Fixture::query("unknown", None))
        .unwrap()
        .items;
    let left = unknown[0].id;
    let right = unknown[1].id;
    let person = people
        .change(Change::Create {
            name: "Concurrency".into(),
            face_id: Some(left),
        })
        .unwrap()
        .unwrap();
    drop(people);
    let database = fixture.db.clone();
    let faces = fixture.faces.clone();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let gate = barrier.clone();
    let writer = std::thread::spawn(move || {
        let mut store = PeopleStore::open(&faces, &database).unwrap();
        gate.wait();
        store
            .change(Change::Decide {
                face_id: right,
                person_id: person,
                decision: "unsure".into(),
            })
            .unwrap();
    });
    barrier.wait();
    fixture.save(&[250., 20.], "concurrent-pipeline");
    writer.join().unwrap();
    let people = fixture.store();
    assert_eq!(people.face(left).unwrap().person_id, Some(person));
    assert_eq!(people.face(right).unwrap().person_id, None);
    assert_eq!(
        people
            .faces(&Fixture::query("unsure", Some(person)))
            .unwrap()
            .items[0]
            .id,
        right
    );
}

#[test]
fn person_gallery_and_seek_skip_unassigned_photos_in_both_directions() {
    let fixture = Fixture::new();
    for name in ["second.jpg", "unassigned.jpg"] {
        std::fs::copy(
            &fixture.photo.path,
            fixture.root.join("originals").join(name),
        )
        .unwrap();
    }
    scan_folder(
        &fixture.root.join("originals"),
        &fixture.db,
        &ScanControl::default(),
        |_| {},
    )
    .unwrap();
    let all = catalog::list_photos(
        &fixture.db,
        &GalleryQuery {
            limit: 100,
            ..Default::default()
        },
    )
    .unwrap();
    let second = all
        .items
        .iter()
        .find(|p| p.path.ends_with("second.jpg"))
        .unwrap();
    let mut face_store = FaceStore::open(&fixture.faces).unwrap();
    let analysis = face_store.load(&fixture.photo, "v1").unwrap().unwrap();
    face_store
        .save_current(&fixture.db, second, "v1", &analysis)
        .unwrap();
    drop(face_store);
    let mut people = fixture.store();
    let original = people
        .faces(&Fixture::query("unknown", None))
        .unwrap()
        .items;
    let id = people
        .change(Change::Create {
            name: "Scoped".into(),
            face_id: Some(original[0].id),
        })
        .unwrap()
        .unwrap();
    let other = original.iter().find(|f| f.photo_id == second.id).unwrap();
    people
        .change(Change::Decide {
            face_id: other.id,
            person_id: id,
            decision: "confirmed".into(),
        })
        .unwrap();
    for oldest in [false, true] {
        let query = GalleryQuery {
            person_id: Some(id),
            limit: 100,
            oldest_first: oldest,
            ..Default::default()
        };
        let page = catalog::list_photos(&fixture.db, &query).unwrap();
        assert_eq!(page.total, 2);
        assert!(page
            .items
            .iter()
            .all(|p| !p.path.ends_with("unassigned.jpg")));
        let neighbors = catalog::photo_neighbors(&fixture.db, page.items[0].id, &query).unwrap();
        assert!(neighbors.previous.is_none());
        assert_eq!(neighbors.next.unwrap().id, page.items[1].id);
        let neighbors = catalog::photo_neighbors(&fixture.db, page.items[1].id, &query).unwrap();
        assert!(neighbors.next.is_none());
        assert_eq!(neighbors.previous.unwrap().id, page.items[0].id);
    }
}

#[test]
fn same_photo_faces_require_a_choice_and_batch_can_be_undone() {
    let f = Fixture::new();
    let mut store = f.store();
    let clusters = store.clusters(0.65).unwrap();
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters[0].count, 2);
    assert_eq!(clusters[0].face_ids.len(), 2);

    assert!(clusters[0].mixed);
    assert!(clusters[0].candidate.is_none());
    assert!(store
        .change(Change::BatchAssign {
            face_ids: clusters[0].face_ids.clone(),
            person_id: None,
            name: Some("Новый Герой".into()),
            direct_face_id: None,
        })
        .is_err());
    assert!(store.people(0, 10, "").unwrap().items.is_empty());

    let batch_id = store
        .change(Change::BatchAssign {
            face_ids: vec![clusters[0].face_ids[0]],
            person_id: None,
            name: Some("Новый Герой".into()),
            direct_face_id: None,
        })
        .unwrap()
        .unwrap();

    let person = store.people(0, 10, "").unwrap().items.remove(0);
    assert_eq!(person.name, "Новый Герой");
    assert_eq!(person.photo_count, 1);

    assert_eq!(store.suggestions(person.id, 0).unwrap().reference_count, 0);
    assert_eq!(store.summary().unwrap().unknown, 1);
    drop(store);
    let mut store = f.store();
    assert_eq!(store.latest_batch().unwrap().unwrap().id, batch_id);
    store.change(Change::UndoBatch { batch_id }).unwrap();
    assert!(store.people(0, 10, "").unwrap().items.is_empty());
    assert_eq!(store.summary().unwrap().unknown, 2);
}

#[test]
fn identity_margin_separates_mixed_groups_and_manual_confirmation_invalidates_undo() {
    let f = Fixture::new();
    let source = f.root.join("originals");
    let samples = [
        ("a-ref", [1., 0.]),
        ("b-ref", [0., 1.]),
        ("a-match", [0.8, 0.6]),
        ("b-match", [0.6, 0.8]),
        ("ambiguous", [0.70710677, 0.70710677]),
    ];
    for (i, (name, _)) in samples.iter().enumerate() {
        image::RgbImage::from_pixel(400, 200, image::Rgb([i as u8 * 35, 30, 90]))
            .save(source.join(format!("{name}.jpg")))
            .unwrap();
    }
    scan_folder(&source, &f.db, &ScanControl::default(), |_| {}).unwrap();
    let photos = catalog::list_photos(
        &f.db,
        &GalleryQuery {
            limit: 50,
            ..Default::default()
        },
    )
    .unwrap();
    let mut store = f.store();
    let mut ids = Vec::new();
    for (name, components) in samples {
        let photo = photos
            .items
            .iter()
            .find(|p| p.path.ends_with(format!("{name}.jpg")))
            .unwrap();
        let mut embedding = [0.; 128];
        embedding[..2].copy_from_slice(&components);
        FaceStore::open(&f.faces)
            .unwrap()
            .save_current(
                &f.db,
                photo,
                "v2",
                &Analysis {
                    width: 400,
                    height: 200,
                    detection_ms: 0.,
                    recognition_ms: 0.,
                    faces: vec![AnalyzedFace {
                        face: Face {
                            bounds: [20., 40., 80., 80.],
                            landmarks: [[1., 1.]; 5],
                            detector_score: 0.99,
                        },
                        embedding: Some(embedding.to_vec()),
                        review_reason: None,
                    }],
                },
            )
            .unwrap();
        ids.push(
            store
                .faces(&FaceQuery {
                    mode: "photo".into(),
                    photo_id: Some(photo.id),
                    limit: 10,
                    ..Default::default()
                })
                .unwrap()
                .items[0]
                .id,
        );
    }
    let [a_ref, b_ref, a_face, b_face, ambiguous] = ids.try_into().unwrap();
    let a = store
        .change(Change::Create {
            name: "А".into(),
            face_id: Some(a_ref),
        })
        .unwrap()
        .unwrap();
    let b = store
        .change(Change::Create {
            name: "Б".into(),
            face_id: Some(b_ref),
        })
        .unwrap()
        .unwrap();
    assert_eq!(store.photo_match(a_face).unwrap().candidate.unwrap().id, a);
    assert_eq!(store.photo_match(b_face).unwrap().candidate.unwrap().id, b);
    assert!(store.photo_match(ambiguous).unwrap().candidate.is_none());
    let groups = store.clusters(0.65).unwrap();
    let mixed = groups
        .iter()
        .find(|g| g.face_ids.contains(&a_face))
        .unwrap();
    assert!(mixed.face_ids.contains(&b_face) && mixed.mixed && mixed.candidate.is_none());
    assert!(store.profile_suggestion(a).unwrap().items.is_empty());
    assert!(store.profile_suggestion(b).unwrap().items.is_empty());

    store
        .change(Change::RejectHint {
            face_id: b_face,
            person_id: a,
        })
        .unwrap();
    assert!(store
        .change(Change::BatchAssign {
            face_ids: vec![a_face, b_face],
            person_id: Some(a),
            name: None,
            direct_face_id: None
        })
        .is_err());
    assert_eq!(store.face(a_face).unwrap().person_id, None);
    let batch = store
        .change(Change::BatchAssign {
            face_ids: vec![a_face],
            person_id: Some(a),
            name: None,
            direct_face_id: None,
        })
        .unwrap()
        .unwrap();
    assert!(!store.face(a_face).unwrap().reference);
    store
        .change(Change::ConfirmAssigned {
            face_id: a_face,
            person_id: a,
        })
        .unwrap();
    assert!(store.face(a_face).unwrap().reference);
    assert!(store.change(Change::UndoBatch { batch_id: batch }).is_err());
    assert_eq!(store.face(a_face).unwrap().person_id, Some(a));
}

#[test]
fn profile_suggestion_combines_unanimous_groups_without_preselecting_overlapping_frames() {
    let f = Fixture::new();
    let source = f.root.join("originals");
    let samples: [(&str, &[[f32; 6]]); 9] = [
        ("a-reference", &[[1., 0., 0., 0., 0., 0.]]),
        ("b-reference", &[[0., 1., 0., 0., 0., 0.]]),
        ("overlap", &[[0.70, 0., 0.714, 0., 0., 0.], [0.70, 0., -0.714, 0., 0., 0.]]),
        ("positive", &[[0.70, 0., 0.714, 0., 0., 0.]]),
        ("negative", &[[0.70, 0., -0.714, 0., 0., 0.]]),
        ("below-threshold", &[[0.58, 0., 0., 0.815, 0., 0.]]),
        ("b-only", &[[0., 0.74, 0., 0., 0.673, 0.]]),
        ("rejected", &[[0.56, 0., 0., 0., 0., 0.828]]),
        ("already-assigned", &[[0.56, 0., 0., 0., 0., -0.828], [1., 0., 0., 0., 0., 0.]]),
    ];
    for (name, _) in samples {
        std::fs::copy(&f.photo.path, source.join(format!("{name}.jpg"))).unwrap();
    }
    scan_folder(&source, &f.db, &ScanControl::default(), |_| {}).unwrap();
    let photos = catalog::list_photos(
        &f.db,
        &GalleryQuery { limit: 50, ..Default::default() },
    ).unwrap();
    let mut store = f.store();
    let mut faces = FaceStore::open(&f.faces).unwrap();
    let mut ids = std::collections::HashMap::new();
    for (name, vectors) in samples {
        let photo = photos.items.iter().find(|p| p.path.ends_with(format!("{name}.jpg"))).unwrap();
        let frames = vectors.iter().enumerate().map(|(index, components)| {
            let mut embedding = [0.; 128];
            embedding[..components.len()].copy_from_slice(components);
            AnalyzedFace {
                face: Face {
                    bounds: [20. + index as f32 * 230., 40., 80., 80.],
                    landmarks: [[1., 1.]; 5],
                    detector_score: 0.99,
                },
                embedding: Some(photobase_faces::normalize(&embedding).unwrap()),
                review_reason: None,
            }
        }).collect();
        faces.save_current(&f.db, photo, "v2", &Analysis {
            width: 400,
            height: 200,
            detection_ms: 0.,
            recognition_ms: 0.,
            faces: frames,
        }).unwrap();
        let mut query = Fixture::query("photo", None);
        query.photo_id = Some(photo.id);
        let mut frames = store.faces(&query).unwrap().items;
        frames.sort_by(|x,y| x.bounds[0].total_cmp(&y.bounds[0]));
        ids.insert(name,frames.into_iter().map(|face| face.id).collect::<Vec<_>>());
    }
    let a = store.change(Change::Create {
        name: "First".into(),
        face_id: Some(ids["a-reference"][0]),
    }).unwrap().unwrap();
    let b = store.change(Change::Create {
        name: "Second".into(),
        face_id: Some(ids["b-reference"][0]),
    }).unwrap().unwrap();
    store.change(Change::NameFace {
        face_id: ids["already-assigned"][1],
        person_id: Some(a),
        name: None,
    }).unwrap();
    store.change(Change::RejectHint { face_id: ids["rejected"][0], person_id: a }).unwrap();

    let card = store.profile_suggestion(a).unwrap();
    assert_eq!(card.source_count,3);
    let mut shown: Vec<_> = card.items.iter().map(|face| face.id).collect();
    shown.sort_unstable();
    let mut expected = ids["overlap"].clone();
    for key in ["positive", "negative", "below-threshold"] {
        expected.push(ids[key][0]);
    }
    expected.sort_unstable();
    assert_eq!(shown,expected);
    let mut checked = card.preselected_face_ids;
    checked.sort_unstable();
    let mut expected = [ids["positive"][0],ids["negative"][0]];
    expected.sort_unstable();
    assert_eq!(checked,expected);
    let card = store.profile_suggestion(b).unwrap();
    assert_eq!(card.source_count,1);
    assert_eq!(card.preselected_face_ids,ids["b-only"]);

    let excluded = ids["positive"][0];
    store.change(Change::ApplyProfileSuggestion {
        profile_id: a, person_id: a, face_ids: vec![], rejected_face_ids: vec![excluded],
    }).unwrap();
    drop(store);
    let store = f.store();
    let overview = store.cluster_overview().unwrap();
    let cards: Vec<_> = overview.profiles.iter().map(|profile| {
        let card = store.profile_suggestion(profile.person.id).unwrap();
        assert_eq!(profile.face_count, card.items.len());
        assert_eq!(profile.photo_count, card.items.iter().map(|face| face.photo_id)
            .collect::<std::collections::HashSet<_>>().len());
        card
    }).collect();
    assert_eq!(cards.len(), 2);
    let mut displayed: Vec<_> = cards.iter().flat_map(|card| card.items.iter().map(|face| face.id))
        .chain(overview.groups.iter().flat_map(|group| group.face_ids.iter().copied())).collect();
    displayed.sort_unstable();
    let mut original: Vec<_> = store.clusters(DEFAULT_GROUP_THRESHOLD).unwrap()
        .into_iter().flat_map(|group| group.face_ids).collect();
    original.sort_unstable();
    assert_eq!(displayed, original);
    assert!(overview.groups.iter().any(|group| group.face_ids == [excluded]));
    assert!(cards.iter().all(|card| !card.items.iter().any(|face| face.id == excluded)));
}
