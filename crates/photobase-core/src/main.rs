use photobase_core::{scan_folder, ScanControl};
use std::path::PathBuf;
use std::sync::Arc;

fn main() {
    if let Err(error) = run() {
        eprintln!("photobase-scan: {error}");
        std::process::exit(1);
    }
}

fn run() -> photobase_core::Result<()> {
    let mut root = None;
    let mut database = None;
    let mut quiet = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--root") => {
                root = Some(PathBuf::from(args.next().ok_or("--root requires a path")?))
            }
            Some("--db") => {
                database = Some(PathBuf::from(args.next().ok_or("--db requires a path")?))
            }
            Some("--quiet") => quiet = true,
            Some("--help") | Some("-h") => {
                println!("photobase-scan --root <photo directory> --db <catalog outside source> [--quiet]\n\nMetadata-only discovery. JSON report on stdout, progress on stderr.\nPhoto contents are not read. Ctrl+C cancels; source files are never modified.");
                return Ok(());
            }
            _ => return Err(format!("Unknown argument: {}", argument.to_string_lossy()).into()),
        }
    }
    let root = root.ok_or("Specify --root; no directories are scanned automatically")?;
    let database = database.ok_or("Specify --db outside the source photo directory")?;
    let control = Arc::new(ScanControl::default());
    let stop = Arc::clone(&control);
    ctrlc::set_handler(move || stop.cancel())?;
    let report = scan_folder(&root, &database, &control, |progress| {
        if !quiet {
            eprintln!(
                "{}: {} candidates, {} new, {} changed, {} unchanged, {} errors, {} ms",
                progress.status,
                progress.candidates,
                progress.added,
                progress.changed,
                progress.unchanged,
                progress.errors,
                progress.elapsed_ms
            );
        }
    })?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report.status != "completed" {
        std::process::exit(2);
    }
    Ok(())
}
