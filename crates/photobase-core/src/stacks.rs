//! Conservative, bounded short bursts. Only revision-matched preview features
//! participate. Manual decisions live independently of disposable features.
use crate::{catalog::PhotoItem, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

pub const PIPELINE: i64 = 2;
pub const MAX_MEMBERS: usize = 64;
const ACTIVE: &str = "JOIN photos p ON p.id=m.photo_id AND p.content_revision=m.revision JOIN photo_gallery g ON g.photo_id=p.id WHERE EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)";
pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    Ok(db)
}
pub fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch("BEGIN IMMEDIATE;
    CREATE TABLE burst_features(photo_id INTEGER PRIMARY KEY REFERENCES photos(id),revision INTEGER NOT NULL,pipeline INTEGER NOT NULL,hash BLOB NOT NULL,pixels BLOB NOT NULL,quality REAL NOT NULL,aspect REAL NOT NULL);
    CREATE TABLE bursts(id INTEGER PRIMARY KEY AUTOINCREMENT,cover_id INTEGER REFERENCES photos(id));
    CREATE TABLE burst_members(photo_id INTEGER PRIMARY KEY REFERENCES photos(id),revision INTEGER NOT NULL,burst_id INTEGER NOT NULL REFERENCES bursts(id));
    CREATE INDEX burst_members_group ON burst_members(burst_id,photo_id);
    CREATE INDEX gallery_burst_time ON photo_gallery(capture_day,capture_sort,photo_id);
    CREATE TABLE burst_exclusions(photo_id INTEGER PRIMARY KEY REFERENCES photos(id));
    CREATE TABLE burst_cover_choices(photo_id INTEGER PRIMARY KEY REFERENCES photos(id),chosen_order INTEGER NOT NULL);
    CREATE TRIGGER burst_revision AFTER UPDATE OF content_revision ON photos WHEN new.content_revision<>old.content_revision BEGIN DELETE FROM burst_members WHERE photo_id=new.id; DELETE FROM burst_features WHERE photo_id=new.id; END;
    CREATE TRIGGER burst_date AFTER UPDATE OF capture_sort ON photo_gallery WHEN new.capture_sort<>old.capture_sort BEGIN DELETE FROM burst_members WHERE photo_id=new.photo_id; DELETE FROM burst_features WHERE photo_id=new.photo_id; END;
    PRAGMA user_version=4; COMMIT;")?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Feature {
    pub hash: u128,
    pub pixels: Vec<u8>,
    pub quality: f64,
    pub aspect: f64,
}
pub fn similar(a: &Feature, b: &Feature) -> bool {
    if a.pixels.len() != 768
        || b.pixels.len() != 768
        || ((a.hash ^ b.hash) as u64).count_ones() > 6
        || ((a.hash ^ b.hash) >> 64).count_ones() > 6
        || (a.aspect / b.aspect - 1.).abs() > 0.02
    {
        return false;
    }
    let squared: f64 = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum();
    let changed = a
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<3>().0.iter())
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(&a, &b)| a.abs_diff(b) > 40))
        .count();
    squared / 768. <= 12f64.powi(2) && changed <= 25
}
fn feature_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Feature> {
    let bytes: Vec<u8> = r.get(0)?;
    Ok(Feature {
        hash: u128::from_le_bytes(
            bytes.as_slice().try_into().map_err(|_| {
                rusqlite::Error::InvalidColumnType(0, "hash".into(), rusqlite::types::Type::Blob)
            })?,
        ),
        pixels: r.get(1)?,
        quality: r.get(2)?,
        aspect: r.get(3)?,
    })
}
pub fn has_feature(db: &Connection, photo: &PhotoItem) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM burst_features WHERE photo_id=?1 AND revision=?2 AND pipeline=?3)",params![photo.id,photo.content_revision,PIPELINE],|r|r.get(0))?)
}
/// Up to 128 nearest candidates and 64 members, never all archive pairs.
/// A new frame must match EVERY current member, plus gap <=3s and span <=10s.
pub fn record(database: &Path, photo: &PhotoItem, feature: &Feature) -> Result<bool> {
    let mut db = open(database)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let sort: Option<String>=tx.query_row("SELECT g.capture_sort FROM photos p JOIN photo_gallery g ON g.photo_id=p.id WHERE p.id=?1 AND p.content_revision=?2 AND g.capture_day IS NOT NULL",params![photo.id,photo.content_revision],|r|r.get(0)).optional()?;
    let Some(sort) = sort else { return Ok(false) };
    if has_feature(&tx, photo)? {
        return Ok(false);
    }
    // A cache/pipeline rebuild may leave the old membership in place. Manual
    // choices are keyed to stable photo identity and survive rebuilding groups.
    tx.execute("DELETE FROM burst_members WHERE photo_id=?1", [photo.id])?;
    tx.execute(
        "INSERT OR REPLACE INTO burst_features VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            photo.id,
            photo.content_revision,
            PIPELINE,
            feature.hash.to_le_bytes().as_slice(),
            feature.pixels,
            feature.quality,
            feature.aspect
        ],
    )?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM burst_exclusions WHERE photo_id=?1)",
        [photo.id],
        |r| r.get::<_, bool>(0),
    )? {
        tx.commit()?;
        return Ok(false);
    }
    let candidates = {
        let mut stmt=tx.prepare("SELECT DISTINCT m.burst_id FROM photo_gallery g JOIN burst_members m ON m.photo_id=g.photo_id JOIN photos p ON p.id=m.photo_id AND p.content_revision=m.revision JOIN burst_features f ON f.photo_id=m.photo_id AND f.revision=m.revision AND f.pipeline=?2 WHERE g.capture_day=substr(?1,1,10) AND g.capture_sort BETWEEN strftime('%Y-%m-%dT%H:%M:%S',?1,'-3 seconds') AND strftime('%Y-%m-%dT%H:%M:%S',?1,'+3 seconds') AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1) ORDER BY m.burst_id LIMIT 128")?;
        let rows = stmt
            .query_map(params![sort, PIPELINE], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let mut selected = None;
    for id in candidates {
        let mut stmt=tx.prepare(&format!("SELECT f.hash,f.pixels,f.quality,f.aspect,abs(unixepoch(g.capture_sort)-unixepoch(?2)) FROM burst_members m JOIN burst_features f ON f.photo_id=m.photo_id AND f.revision=m.revision AND f.pipeline={PIPELINE} {ACTIVE} AND m.burst_id=?1 AND g.capture_day=substr(?2,1,10)"))?;
        let members = stmt
            .query_map(params![id, sort], |r| {
                Ok((feature_row(r)?, r.get::<_, i64>(4)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let total_members: i64 = tx.query_row(
            &format!("SELECT count(*) FROM burst_members m {ACTIVE} AND m.burst_id=?1"),
            [id],
            |r| r.get(0),
        )?;
        // Complete span includes the previous min/max, not just the new distance.
        let span:i64=tx.query_row(&format!("SELECT coalesce(unixepoch(max(g.capture_sort))-unixepoch(min(g.capture_sort)),0) FROM burst_members m {ACTIVE} AND m.burst_id=?1"),[id],|r|r.get(0))?;
        let extended:i64=tx.query_row(&format!("SELECT max(unixepoch(?2),unixepoch(max(g.capture_sort)))-min(unixepoch(?2),unixepoch(min(g.capture_sort))) FROM burst_members m {ACTIVE} AND m.burst_id=?1"),params![id,sort],|r|r.get(0))?;
        if !members.is_empty()
            && members.len() == total_members as usize
            && members.len() < MAX_MEMBERS
            && span <= 10
            && extended <= 10
            && members.iter().all(|(f, d)| *d <= 10 && similar(feature, f))
        {
            selected = Some(id);
            break;
        }
    }
    let joined = selected.is_some();
    let id = match selected {
        Some(id) => id,
        None => {
            tx.execute("INSERT INTO bursts DEFAULT VALUES", [])?;
            tx.last_insert_rowid()
        }
    };
    tx.execute(
        "INSERT INTO burst_members VALUES(?1,?2,?3)",
        params![photo.id, photo.content_revision, id],
    )?;
    tx.commit()?;
    Ok(joined)
}

#[derive(Deserialize)]
pub struct Change {
    pub action: String,
    pub stack_id: i64,
    pub photo_id: Option<i64>,
}
pub fn change(database: &Path, change: &Change) -> Result<()> {
    let mut db = open(database)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let contains = |id: i64| -> Result<bool> {
        Ok(tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM burst_members m JOIN burst_features f ON f.photo_id=m.photo_id AND f.revision=m.revision AND f.pipeline={PIPELINE} {ACTIVE} AND m.burst_id=?1 AND m.photo_id=?2)"),params![change.stack_id,id],|r|r.get(0))?)
    };
    match change.action.as_str() {
        "cover" => {
            let id = change.photo_id.ok_or("Выберите снимок")?;
            if !contains(id)? {
                return Err("Серия изменилась. Откройте её снова.".into());
            }
            tx.execute("INSERT INTO burst_cover_choices(photo_id,chosen_order) VALUES(?1,(SELECT coalesce(max(chosen_order),0)+1 FROM burst_cover_choices)) ON CONFLICT(photo_id) DO UPDATE SET chosen_order=excluded.chosen_order",[id])?;
            tx.execute(
                "UPDATE bursts SET cover_id=?2 WHERE id=?1",
                params![change.stack_id, id],
            )?;
        }
        "exclude" => {
            let id = change.photo_id.ok_or("Выберите снимок")?;
            if !contains(id)? {
                return Err("Серия изменилась. Откройте её снова.".into());
            }
            tx.execute("INSERT OR IGNORE INTO burst_exclusions VALUES(?1)", [id])?;
            tx.execute("DELETE FROM burst_members WHERE photo_id=?1", [id])?;
        }
        "dissolve" => {
            let current = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM burst_members m JOIN burst_features f ON f.photo_id=m.photo_id AND f.revision=m.revision AND f.pipeline=?2 WHERE m.burst_id=?1)",
                params![change.stack_id, PIPELINE],
                |r| r.get::<_, bool>(0),
            )?;
            if !current {
                return Err("Серия изменилась. Откройте её снова.".into());
            }
            tx.execute("INSERT OR IGNORE INTO burst_exclusions SELECT photo_id FROM burst_members WHERE burst_id=?1",[change.stack_id])?;
            tx.execute(
                "DELETE FROM burst_members WHERE burst_id=?1",
                [change.stack_id],
            )?;
        }
        _ => return Err("Неизвестное действие с серией".into()),
    }
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct StackInfo {
    pub id: i64,
    pub total: u64,
    pub matching: u64,
    pub cover_id: i64,
}

/// Shared validity joins for paged SQL. Cover fallback automatically handles a
/// missing/changed original. The durable manual choice is never overwritten.
pub fn members_sql() -> String {
    format!("SELECT m.burst_id,m.photo_id,f.quality,b.cover_id,coalesce(c.chosen_order,0) manual_order FROM burst_members m JOIN photos p ON p.id=m.photo_id AND p.content_revision=m.revision JOIN burst_features f ON f.photo_id=p.id AND f.revision=p.content_revision AND f.pipeline={PIPELINE} JOIN bursts b ON b.id=m.burst_id LEFT JOIN burst_cover_choices c ON c.photo_id=p.id WHERE EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)")
}
