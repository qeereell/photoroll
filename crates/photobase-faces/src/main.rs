//! Bounded read-only archive probe; not yet the desktop background worker.
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, Result, ScanControl,
};
use photobase_faces::{align_crop, cosine, detector_image, store::FaceStore, Engine, PIPELINE_KEY};
use serde_json::json;
use std::{fs, path::Path, time::Instant};

fn run(runtime: &Path, models: &Path, root: &Path, work: &Path, limit: u32) -> Result<()> {
    if !(1..=200).contains(&limit) {
        return Err("Probe limit must be 1..200 photos".into());
    }
    let root = root.canonicalize()?;
    fs::create_dir_all(work)?;
    let work = work.canonicalize()?;
    if work.starts_with(&root) {
        return Err("Face artifacts must be outside source photos".into());
    }
    let database = work.join("catalog.sqlite");
    scan_folder(&root, &database, &ScanControl::default(), |_| {})?;
    let started = Instant::now();
    let mut engine = Engine::load(runtime, models, 2)?;
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;
    let page = catalog::list_photos(
        &database,
        &GalleryQuery {
            limit,
            ..Default::default()
        },
    )?;
    let mut photos = Vec::new();
    let mut vectors = Vec::new();
    let mut errors = 0;
    let mut total_faces = 0;
    let mut store = FaceStore::open(&work.join("faces.sqlite"))?;
    let mut cache_hits = 0;
    let evidence = work.join(PIPELINE_KEY);
    fs::create_dir_all(evidence.join("crops"))?;
    fs::create_dir_all(evidence.join("detector-inputs"))?;
    for photo in page.items {
        let before = fs::metadata(&photo.path)?;
        let started = Instant::now();
        let result = (|| -> Result<serde_json::Value> {
            let preview = photobase_media::preview(&database, &work.join("cache"), photo.id, 2048)?;
            let decode_ms = started.elapsed().as_secs_f64() * 1000.0;
            let analysis_started = Instant::now();
            let cached = store.load(&photo, PIPELINE_KEY)?;
            let cache_hit = cached.is_some();
            let mut image = None;
            let analysis = if let Some(cached) = cached {
                cached
            } else {
                image = Some(image::open(&preview.path)?.to_rgb8());
                engine.analyze(image.as_ref().unwrap())?
            };
            let analysis_ms = analysis_started.elapsed().as_secs_f64() * 1000.0;
            let current = fs::metadata(&photo.path)?;
            let indexed = catalog::get_photo(&database, photo.id)?;
            if current.len() != before.len()
                || current.modified()? != before.modified()?
                || indexed.content_revision != photo.content_revision
            {
                return Err("Source changed during face analysis; rescan required".into());
            }
            if cache_hit {
                cache_hits += 1;
            } else {
                store.save(&photo, PIPELINE_KEY, &analysis)?;
            }
            total_faces += analysis.faces.len();
            // A few exact prepared inputs/crops allow an independent OpenCV reference comparison.
            let detector_path = evidence
                .join("detector-inputs")
                .join(format!("{}-r{}.png", photo.id, photo.content_revision));
            let missing_crop = analysis.faces.iter().enumerate().any(|(index, face)| {
                face.embedding.is_some()
                    && !evidence
                        .join("crops")
                        .join(format!(
                            "{}-r{}-{index}.png",
                            photo.id, photo.content_revision
                        ))
                        .is_file()
            });
            if image.is_none() && ((photos.len() < 8 && !detector_path.is_file()) || missing_crop) {
                image = Some(image::open(&preview.path)?.to_rgb8());
            }
            if photos.len() < 8 && !detector_path.is_file() {
                detector_image(image.as_ref().unwrap())?
                    .0
                    .save(&detector_path)?;
            }
            for (index, face) in analysis.faces.iter().enumerate() {
                if let Some(embedding) = &face.embedding {
                    let crop = evidence.join("crops").join(format!(
                        "{}-r{}-{index}.png",
                        photo.id, photo.content_revision
                    ));
                    if !crop.is_file() {
                        align_crop(image.as_ref().unwrap(), &face.face.landmarks)?.save(&crop)?;
                    }
                    vectors.push((photo.id, index, embedding.clone(), crop));
                }
            }
            Ok(
                json!({"preview": preview.path, "decode_and_cache_ms": decode_ms, "analysis_cache_hit": cache_hit, "current_analysis_or_lookup_ms": analysis_ms,
                    "detector_input": detector_path, "crop_files": analysis.faces.iter().enumerate().map(|(index, face)| face.embedding.as_ref().map(|_| evidence.join("crops").join(format!("{}-r{}-{index}.png", photo.id, photo.content_revision)))).collect::<Vec<_>>(), "analysis": analysis}),
            )
        })();
        let after = fs::metadata(&photo.path)?;
        let unchanged = before.len() == after.len() && before.modified()? == after.modified()?;
        photos.push(match result {
            Ok(result) => json!({"photo_id": photo.id, "source": photo.path, "status": "ok", "unchanged_size_mtime": unchanged, "result": result}),
            Err(error) => { errors += 1; json!({"photo_id": photo.id, "source": photo.path, "status": "error", "error": error.to_string(), "unchanged_size_mtime": unchanged}) }
        });
        eprintln!("{}/{} photos, {} faces", photos.len(), limit, total_faces);
    }
    // Diagnostic nearest neighbours only. Never assign identities or merge by a guessed threshold.
    let mut neighbours = Vec::new();
    for (photo_id, index, embedding, crop) in &vectors {
        let mut ranked = Vec::new();
        for (other_photo, other_index, other, _) in &vectors {
            if photo_id == other_photo {
                continue;
            }
            ranked.push((cosine(embedding, other)?, *other_photo, *other_index));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        ranked.truncate(5);
        neighbours.push(json!({"photo_id": photo_id, "face_index": index, "crop": crop,
            "proposals_only": true, "nearest": ranked.into_iter().map(|(score, photo, face)| json!({"photo_id": photo, "face_index": face, "cosine": score})).collect::<Vec<_>>() }));
    }
    let report = json!({"scope": "Local Rust CPU prototype; no identity labels, no automatic groups, not an accuracy benchmark",
        "threads_per_session": 2, "detector_edge": 640, "detector_threshold": 0.85, "max_photos": limit,
        "load_ms": load_ms, "photos": photos, "faces": total_faces, "embeddings": vectors.len(),
        "errors": errors, "analysis_cache_hits": cache_hits, "pipeline_key": PIPELINE_KEY, "nearest_neighbour_proposals": neighbours,
    });
    fs::write(
        work.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!(
        "{} photos, {total_faces} faces, {} embeddings, {errors} errors. Report: {}",
        photos.len(),
        vectors.len(),
        work.join("report.json").display()
    );
    if errors != 0 {
        return Err("Some images failed; see face report".into());
    }
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 5 {
        eprintln!("Usage: photobase-faces <onnxruntime.dll> <models-dir> <photo-root> <work-dir> <limit:1..200>");
        std::process::exit(2);
    }
    let result = args[4]
        .to_str()
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or_else(|| "Invalid photo limit".into())
        .and_then(|limit| {
            run(
                Path::new(&args[0]),
                Path::new(&args[1]),
                Path::new(&args[2]),
                Path::new(&args[3]),
                limit,
            )
        });
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
