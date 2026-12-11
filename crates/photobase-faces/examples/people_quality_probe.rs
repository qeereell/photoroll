//! Development-only labeled AT&T evaluation. Not shipped with the application.
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, Result, ScanControl,
};
use photobase_faces::{
    people::{Change, PeopleStore},
    store::FaceStore,
    Engine, PIPELINE_KEY,
};
use rusqlite::{params, Connection};
use serde_json::json;
use std::{collections::BTreeMap, path::PathBuf, time::Instant};

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 2 && args[0] == "--ui-005" {
        return review_quality(PathBuf::from(&args[1]));
    }
    if args.len() != 4 {
        return Err("Usage: people_quality_probe <runtime> <models> <photos> <work>".into());
    }
    let runtime = PathBuf::from(&args[0]);
    let models = PathBuf::from(&args[1]);
    let photos = PathBuf::from(&args[2]);
    let work = PathBuf::from(&args[3]);
    std::fs::create_dir_all(&work)?;
    let catalog = work.join("catalog.sqlite");
    let faces = work.join("faces.sqlite");
    scan_folder(&photos, &catalog, &ScanControl::default(), |_| {})?;
    let mut engine = Engine::load(&runtime, &models, 2)?;
    let mut store = FaceStore::open(&faces)?;
    let start = Instant::now();
    let mut detected = 0;
    let mut missing = Vec::new();
    let mut offset = 0;
    loop {
        let page = catalog::list_photos(
            &catalog,
            &GalleryQuery {
                offset,
                limit: 100,
                ..Default::default()
            },
        )?;
        if page.items.is_empty() {
            break;
        }
        for photo in page.items {
            let analysis = engine.analyze(&image::open(&photo.path)?.to_rgb8())?;
            if analysis.faces.len() == 1 && analysis.faces[0].embedding.is_some() {
                detected += 1;
            } else {
                missing.push(photo.path.clone());
            }
            store.save_current(&catalog, &photo, PIPELINE_KEY, &analysis)?;
        }
        offset += 100;
    }
    let extraction_seconds = start.elapsed().as_secs_f64();
    drop(store);
    drop(engine);
    let db = Connection::open(&faces)?;
    let mut labels = BTreeMap::<i64, (i64, i64)>::new();
    let mut vectors = BTreeMap::<i64, Vec<f32>>::new();
    for row in db.prepare("SELECT n.id,n.path,v.embedding FROM face_anchors n JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal WHERE v.embedding IS NOT NULL AND (SELECT COUNT(*) FROM face_vectors x WHERE x.path=v.path)=1")?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,Vec<u8>>(2)?)))? {
        let (id,path,bytes)=row?;let path=PathBuf::from(path);
        let subject=path.parent().unwrap().file_name().unwrap().to_string_lossy()[1..].parse::<i64>()?;
        let sample=path.file_stem().unwrap().to_string_lossy().parse::<i64>()?;
        labels.insert(id,(subject,sample));vectors.insert(id,bytes.as_chunks::<4>().0.iter().map(|v|f32::from_le_bytes(*v)).collect());
    }
    let mut reports = Vec::new();
    for (method, n, negatives) in [
        ("old_max3_top12", 3, false),
        ("centroid3_floor", 3, false),
        ("centroid5_floor", 5, false),
        ("centroid5_floor_negatives", 5, true),
    ] {
        db.execute("DELETE FROM face_decisions", [])?;
        db.execute("DELETE FROM people_history", [])?;
        db.execute("UPDATE face_anchors SET person_id=NULL,not_face=0", [])?;
        db.execute("DELETE FROM people", [])?;
        for person in 1..=41 {
            db.execute(
                "INSERT INTO people(id,name,name_key) VALUES(?1,?2,?2)",
                params![person, format!("AT&T subject {person}")],
            )?;
        }
        for (id, (person, sample)) in &labels {
            // Photos 6..10 are held out for every configuration; 4..5 are parked for n=3.
            if *sample <= 5 {
                db.execute(
                    "UPDATE face_anchors SET person_id=?2 WHERE id=?1",
                    params![id, if *sample <= n { *person } else { 41 }],
                )?;
                if *sample <= n {
                    db.execute(
                        "INSERT INTO face_decisions VALUES(?1,?2,'confirmed')",
                        params![id, person],
                    )?;
                }
            }
        }
        let mut tp = 0;
        let mut fp = 0;
        let mut fn_count = 0;
        let mut abstain = 0;
        let mut queries = 0;
        let mut eligible_total = 0;
        let mut judged_positive_total = 0;
        let mut judged_negative_total = 0;
        let mut details = Vec::new();
        for person in 1..=40 {
            let references: Vec<_> = labels
                .iter()
                .filter(|(_, (p, s))| *p == person && *s <= n)
                .map(|(id, _)| *id)
                .collect();
            if negatives {
                // One fixed enrollment image from each OTHER subject. No held-out image leaks.
                for (id, (p, s)) in &labels {
                    if *p != person && *s == 1 {
                        db.execute(
                            "INSERT INTO face_decisions VALUES(?1,?2,'rejected')",
                            params![id, person],
                        )?;
                    }
                }
            }
            let expected: Vec<_> = labels
                .iter()
                .filter(|(_, (p, s))| *p == person && *s >= 6)
                .map(|(id, _)| *id)
                .collect();
            let (proposed, eligible) = if method == "old_max3_top12" && references.is_empty() {
                (Vec::new(), 0)
            } else if method == "old_max3_top12" {
                let mut scored: Vec<_> = labels
                    .iter()
                    .filter(|(_, (_, s))| *s >= 6)
                    .map(|(id, _)| {
                        let score = references
                            .iter()
                            .map(|r| photobase_faces::cosine(&vectors[r], &vectors[id]).unwrap())
                            .max_by(f32::total_cmp)
                            .unwrap();
                        (*id, score)
                    })
                    .collect();
                scored.sort_by(|a, b| b.1.total_cmp(&a.1));
                scored.truncate(12);
                (scored.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), 0)
            } else {
                let result = PeopleStore::open(&faces, &catalog)?.suggestions(person, 0)?;
                (
                    result.items.into_iter().map(|f| f.id).collect(),
                    result.eligible,
                )
            };
            let correct = proposed.iter().filter(|id| expected.contains(id)).count();
            let wrong = proposed.len() - correct;
            tp += correct;
            fp += wrong;
            fn_count += expected.len() - correct;
            abstain += usize::from(proposed.is_empty());
            queries += 1;
            eligible_total += eligible;
            judged_positive_total += expected.len();
            judged_negative_total += labels
                .values()
                .filter(|(p, s)| *p != person && *s >= 6)
                .count();
            details.push(json!({"subject":person,"references":references.len(),"expected":expected.len(),"proposals":proposed.len(),"tp":correct,"fp":wrong,"fn":expected.len()-correct}));
        }
        reports.push(json!({"method":method,"enrollment_samples_per_subject":n,"queries":queries,"tp":tp,"fp":fp,"fn":fn_count,"precision":if tp+fp>0 {tp as f64/(tp+fp)as f64}else{0.},"recall_among_detected_heldout":tp as f64/(tp+fn_count)as f64,"end_to_end_heldout_recall_of_200":tp as f64/200.,"empty_queries":abstain,"eligible_total_before_top12":eligible_total,"judged_positive_comparisons":judged_positive_total,"judged_negative_comparisons":judged_negative_total,"details":details}));
    }
    let report = json!({"dataset":"AT&T Laboratories Cambridge Database of Faces (40 subjects x 10, 92x112 grayscale)","photos":400,"single_face_embeddings":detected,"missing_or_multiple":missing,"extraction_seconds":extraction_seconds,"split":"Fixed enrollment samples 1..3 or 1..5; held-out 6..10. Public labels from subject directories, not inferred. Same heldout set in all configurations; no threshold tuning on heldout.","limitations":"Small frontal grayscale public set, not the user's archive, no toys, children or archive demographic coverage established. Same subjects across enrollment/test; images disjoint. LFW 0.363 is provisional, never an identity probability.","runtime":"Actual production Rust Engine + PeopleStore/SQLite; old ranking reconstructed for comparison only","pipeline":PIPELINE_KEY,"results":reports});
    std::fs::write(
        work.join("quality-report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
fn review_quality(work: PathBuf) -> Result<()> {
    let catalog = work.join("catalog.sqlite");
    let faces = work.join("faces.sqlite");
    let db = Connection::open(&faces)?;
    let mut query = db.prepare("SELECT n.id,n.path FROM face_anchors n JOIN face_bindings b ON b.anchor_id=n.id
        JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal WHERE n.current=1 AND v.embedding IS NOT NULL
        AND (SELECT COUNT(*) FROM face_vectors x WHERE x.path=v.path)=1")?;
    let mut labels = BTreeMap::new();
    for row in query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, path) = row?;
        let path = PathBuf::from(path);
        let subject: i64 = path
            .parent()
            .ok_or("Missing subject directory")?
            .file_name()
            .ok_or("Missing subject")?
            .to_string_lossy()
            .trim_start_matches('s')
            .parse()?;
        let sample: i64 = path
            .file_stem()
            .ok_or("Missing sample")?
            .to_string_lossy()
            .parse()?;
        labels.insert(id, (subject, sample));
    }
    let photos: i64 =
        Connection::open(&catalog)?.query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
    if photos != 400
        || labels.is_empty()
        || labels
            .values()
            .any(|&(subject, sample)| !(1..=40).contains(&subject) || !(1..=10).contains(&sample))
    {
        return Err(
            "Expected a disposable SQLite copy of the labeled 400-image AT&T control".into(),
        );
    }
    drop(query);
    db.execute_batch(
        "BEGIN IMMEDIATE;
      DELETE FROM face_decisions;
      UPDATE face_anchors SET person_id=NULL,not_face=0;
      DELETE FROM people;
      DELETE FROM people_history;
      COMMIT;",
    )?;
    let mut store = PeopleStore::open(&faces, &catalog)?;
    let mut people = BTreeMap::new();
    let mut enrolled = 0;
    for (&id, &(subject, sample)) in &labels {
        if subject > 30 || sample > 5 {
            continue;
        }
        if let Some(person) = people.get(&subject) {
            store.change(Change::Decide {
                face_id: id,
                person_id: *person,
                decision: "confirmed".into(),
            })?;
        } else {
            let person = store
                .change(Change::Create {
                    name: format!("Subject {subject}"),
                    face_id: Some(id),
                })?
                .ok_or("Missing enrolled person")?;
            people.insert(subject, person);
        }
        enrolled += 1;
    }
    let clusters = store.clusters(0.65)?;
    let (mut correct, mut wrong, mut abstain, mut false_accept, mut correct_absent) =
        (0, 0, 0, 0, 0);
    let (mut group_correct, mut group_wrong, mut group_no_hint, mut group_absent_hint) =
        (0, 0, 0, 0);
    for cluster in &clusters {
        for member in &cluster.members {
            let Some(&(subject, sample)) = labels.get(&member.face_id) else {
                continue;
            };
            if sample <= 5 {
                continue;
            }
            if let Some(person) = people.get(&subject) {
                match member.candidate_id {
                    Some(candidate) if candidate == *person => correct += 1,
                    Some(_) => wrong += 1,
                    None => abstain += 1,
                }
                match cluster.candidate.as_ref().map(|candidate| candidate.id) {
                    Some(candidate) if candidate == *person => group_correct += 1,
                    Some(_) => group_wrong += 1,
                    None => group_no_hint += 1,
                }
            } else {
                if member.candidate_id.is_some() {
                    false_accept += 1;
                } else {
                    correct_absent += 1;
                }
                if cluster.candidate.is_some() {
                    group_absent_hint += 1;
                }
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "dataset":"AT&T Database of Faces; saved production YuNet/SFace vectors",
            "protocol":"Subjects 1–30 enrolled with images 1–5. Images 6–10 tested. Subjects 31–40 absent from names.",
            "enrolled": enrolled, "single_face_detections":labels.len(),
            "face": {"correct":correct,"wrong":wrong,"abstain":abstain,"unknown_false_accept":false_accept,"unknown_no_hint":correct_absent},
            "group": {"correct_card_for_labeled_member":group_correct,"wrong_card_for_labeled_member":group_wrong,
                "labeled_member_no_hint":group_no_hint,"unknown_member_in_named_group":group_absent_hint,
                "mixed_or_same_photo":clusters.iter().filter(|group|group.mixed).count()},
            "notes":"The current Rust group and identity scorer measures hints before human review. Group counts include members left unselected by default."
        }))?
    );
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
