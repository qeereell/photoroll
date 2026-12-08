//! Headless measurement of exactly the Queue used by the desktop, not the diagnostic CLI.
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, Result, ScanControl,
};
use photobase_faces::queue::{Assets, Queue};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 4 {
        return Err(
            "Usage: queue_probe <root> <data-outside-root> <face-assets> <scan|run|exercise>"
                .into(),
        );
    }
    let root = PathBuf::from(&args[0]).canonicalize()?;
    let data = std::path::absolute(PathBuf::from(&args[1]))?;
    if data.starts_with(&root) {
        return Err("Artifacts must be outside originals".into());
    }
    fs::create_dir_all(&data)?;
    let database = data.join("catalog.sqlite");
    scan_folder(&root, &database, &ScanControl::default(), |_| {})?;
    if args[3] == "scan" {
        return Ok(());
    }
    let foreground = Arc::new(AtomicUsize::new(0));
    let queue = Queue::new(
        database.clone(),
        data.clone(),
        Assets::discover(PathBuf::from(&args[2]).canonicalize()?),
        foreground.clone(),
    )?;
    queue.start()?;
    let started = Instant::now();
    let mut paused = false;
    let mut cancelled = false;
    let mut query_ms = Vec::new();
    let mut preview_ms = Vec::new();
    let mut states = Vec::new();
    while queue.status().active() {
        if started.elapsed() > Duration::from_secs(300) {
            queue.shutdown();
            return Err("Queue timeout".into());
        }
        let status = queue.status();
        if states.last().map(|s: &String| s.as_str()) != Some(&status.status) {
            states.push(status.status.clone());
        }
        if args[3] == "exercise" && status.processed >= 3 && !paused {
            queue.control("pause")?;
            while queue.status().status != "paused" && queue.status().active() {
                thread::sleep(Duration::from_millis(2));
            }
            let count = queue.status().processed;
            thread::sleep(Duration::from_millis(120));
            assert_eq!(queue.status().processed, count);
            states.push("paused-count-stable".into());
            queue.control("resume")?;
            paused = true;
        } else if args[3] == "exercise" && status.processed >= 8 && paused && !cancelled {
            queue.control("cancel")?;
            while queue.status().active() {
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(queue.status().status, "cancelled");
            states.push(format!("cancelled-after-{}", queue.status().processed));
            queue.start()?;
            cancelled = true;
        }
        let tick = Instant::now();
        let page = catalog::list_photos(
            &database,
            &GalleryQuery {
                limit: 50,
                ..Default::default()
            },
        )?;
        query_ms.push(tick.elapsed().as_secs_f64() * 1000.0);
        if preview_ms.len() < 12 {
            if let Some(photo) = page.items.get(preview_ms.len() % page.items.len()) {
                foreground.fetch_add(1, Ordering::AcqRel);
                let tick = Instant::now();
                let preview =
                    photobase_media::preview(&database, &data.join("thumbnails"), photo.id, 512);
                foreground.fetch_sub(1, Ordering::AcqRel);
                preview?;
                preview_ms.push(tick.elapsed().as_secs_f64() * 1000.0);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = queue.status();
    queue.shutdown();
    if args[3] == "exercise" {
        assert!(paused && cancelled, "Need a sample of at least 10 photos");
    }
    let report = json!({"scope":"Actual desktop Queue in headless Rust harness, no WebView; warmed OS cache; one inference thread, 32-row pages", "status":status,"query_ms":query_ms,"preview_ms":preview_ms,"states":states,"process_elapsed_ms":started.elapsed().as_millis()});
    fs::write(
        data.join(format!("queue-{}.json", args[3].to_string_lossy())),
        serde_json::to_vec_pretty(&report)?,
    )?;
    println!("{report}");
    if status.errors > 0 || status.status != "completed" {
        return Err("Queue failed: see report".into());
    }
    Ok(())
}
