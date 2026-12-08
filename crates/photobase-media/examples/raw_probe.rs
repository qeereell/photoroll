//! Read-only integration probe. All generated files go to the chosen work directory.
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, Result, ScanControl,
};
use photobase_media::{preview, raw};
use serde_json::json;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

fn run(sources: &Path, workspace: &Path) -> Result<()> {
    let sources: Vec<PathBuf> = serde_json::from_slice(&fs::read(sources)?)?;
    fs::create_dir_all(workspace)?;
    let workspace = workspace.canonicalize()?;
    let database = workspace.join("catalog.sqlite");
    let cache = workspace.join("cache");
    let mut roots = HashSet::new();
    for source in &sources {
        if !raw::is_raw(source) {
            return Err("Probe accepts CR2/NEF/ARW/DNG only".into());
        }
        let root = source.parent().ok_or("No source parent")?.canonicalize()?;
        if workspace.starts_with(&root) {
            return Err("Work directory must be outside photo roots".into());
        }
        if roots.insert(root.clone()) {
            scan_folder(&root, &database, &ScanControl::default(), |_| {})?;
        }
    }
    let mut results = Vec::new();
    for source in sources {
        let source = source.canonicalize()?;
        let before = fs::metadata(&source)?;
        let started = Instant::now();
        let info = raw::inspect(&source);
        let inspect_ms = started.elapsed().as_secs_f64() * 1000.0;
        let result = (|| -> Result<serde_json::Value> {
            let info = info?;
            let photos = catalog::list_photos(
                &database,
                &GalleryQuery {
                    search: source
                        .file_name()
                        .ok_or("No source name")?
                        .to_string_lossy()
                        .into_owned(),
                    limit: 200,
                    ..Default::default()
                },
            )?;
            let photo = photos
                .items
                .into_iter()
                .find(|p| p.path == source)
                .ok_or("Indexed source not found")?;
            let started = Instant::now();
            let small = preview(&database, &cache, photo.id, 512)?;
            let small_ms = started.elapsed().as_secs_f64() * 1000.0;
            let started = Instant::now();
            let large = preview(&database, &cache, photo.id, 2048)?;
            let large_ms = started.elapsed().as_secs_f64() * 1000.0;
            let started = Instant::now();
            let cached = preview(&database, &cache, photo.id, 512)?;
            let cached_ms = started.elapsed().as_secs_f64() * 1000.0;
            Ok(
                json!({"inspect": info, "inspect_ms": inspect_ms, "thumbnail_ms": small_ms,
                "large_preview_ms": large_ms, "cached_ms": cached_ms, "cache_hit": cached.cache_hit,
                "thumbnail": small.path, "large_preview": large.path, "details": large.details}),
            )
        })();
        let after = fs::metadata(&source)?;
        let unchanged = before.len() == after.len() && before.modified()? == after.modified()?;
        results.push(match result {
            Ok(value) => json!({"source": source, "source_bytes": before.len(), "unchanged_size_mtime": unchanged, "status": "ok", "result": value}),
            Err(error) => json!({"source": source, "source_bytes": before.len(), "unchanged_size_mtime": unchanged, "status": "error", "error": error.to_string()}),
        });
    }
    let errors = results.iter().filter(|v| v["status"] != "ok").count();
    fs::write(
        workspace.join("report.json"),
        serde_json::to_vec_pretty(&json!({
            "scope": "real files, local Rust media pipeline, no Windows UI; timings have OS cache effects",
            "files": results, "errors": errors,
        }))?,
    )?;
    println!(
        "{} files, {errors} errors; {}",
        results.len(),
        workspace.join("report.json").display()
    );
    if errors != 0 {
        return Err("Some RAW previews could not be generated; see report".into());
    }
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        eprintln!("Usage: raw_probe <sources.json> <external-work-directory>");
        std::process::exit(2);
    }
    if let Err(error) = run(Path::new(&args[0]), Path::new(&args[1])) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
