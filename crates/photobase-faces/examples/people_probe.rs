//! Development-only reanalysis harness; never shipped in the desktop package.
use photobase_core::catalog;
use photobase_faces::store::FaceStore;
use std::path::PathBuf;
fn main() -> photobase_core::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let data = PathBuf::from(args.get(1).ok_or("data directory")?);
    let id: i64 = args.get(2).ok_or("photo id")?.parse()?;
    let action = args.get(3).ok_or("action")?;
    let catalog = data.join("catalog.sqlite");
    let path = data.join("faces.sqlite");
    let photo = catalog::get_photo(&catalog, id)?;
    let db = rusqlite::Connection::open(&path)?;
    if action == "invalidate_all" {
        db.execute(
            "UPDATE face_analyses SET pipeline_key='native-people-reanalysis'",
            [],
        )?;
        return Ok(());
    }
    let key: String = db.query_row(
        "SELECT pipeline_key FROM face_analyses WHERE path=?1",
        [photo.path.to_string_lossy().as_ref()],
        |r| r.get(0),
    )?;
    drop(db);
    let mut store = FaceStore::open(&path)?;
    let mut analysis = store.load(&photo, &key)?.ok_or("no current analysis")?;
    analysis.faces.reverse();
    if action == "drift" {
        for face in &mut analysis.faces {
            face.face.bounds[0] += 0.25;
        }
    }
    store.save_current(
        &catalog,
        &photo,
        &format!("people-probe-{action}"),
        &analysis,
    )?;
    Ok(())
}
