use crate::catalog::{self, PhotoItem};
use crate::Result;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS portrait_pairs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            blurred_id INTEGER NOT NULL UNIQUE REFERENCES photos(id) ON DELETE CASCADE,
            sharp_id INTEGER NOT NULL UNIQUE REFERENCES photos(id) ON DELETE CASCADE,
            blurred_revision INTEGER NOT NULL,
            sharp_revision INTEGER NOT NULL,
            preferred_id INTEGER NOT NULL CHECK(preferred_id IN (blurred_id,sharp_id)),
            CHECK(blurred_id<>sharp_id)
        );",
    )?;
    Ok(())
}

// Both revisions must still refer to the files the user confirmed.
pub(crate) const CURRENT: &str = "JOIN photos blurred ON blurred.id=pp.blurred_id
    AND blurred.content_revision=pp.blurred_revision
    JOIN photos sharp ON sharp.id=pp.sharp_id AND sharp.content_revision=pp.sharp_revision";

#[derive(Debug, Serialize)]
pub struct Portrait {
    id: i64,
    preferred_id: i64,
    blurred: Option<PhotoItem>,
    sharp: Option<PhotoItem>,
}

pub fn for_photo(database: &Path, id: i64) -> Result<Option<Portrait>> {
    let mut db = catalog::open(database)?;
    let tx = db.transaction()?;
    let pair = tx.query_row(
        &format!("SELECT pp.id,pp.preferred_id,pp.blurred_id,pp.sharp_id
         FROM portrait_pairs pp {CURRENT} WHERE ?1 IN (pp.blurred_id,pp.sharp_id)
         AND (pp.blurred_id=?1 OR pp.sharp_id=?1)"),
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional()?;
    let Some((id, preferred_id, blurred_id, sharp_id)) = pair else {
        return Ok(None);
    };
    let available = |id| -> Result<Option<PhotoItem>> {
        Ok(catalog::photo_on(&tx, id)?.filter(|photo| photo.path.is_file()))
    };
    Ok(Some(Portrait {
        id,
        preferred_id,
        blurred: available(blurred_id)?,
        sharp: available(sharp_id)?,
    }))
}

#[derive(Debug, Deserialize)]
pub struct Version {
    id: i64,
    content_revision: i64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Change {
    Link { stack_id: i64, blurred: Version, sharp: Version },
    Prefer { pair_id: i64, photo_id: i64 },
    Unlink { pair_id: i64 },
}

pub fn change(database: &Path, change: Change) -> Result<()> {
    let mut db = catalog::open(database)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match change {
        Change::Link { stack_id, blurred, sharp } => {
            if blurred.id == sharp.id {
                return Err("Выберите два разных файла".into());
            }
            let members = crate::stacks::members_sql();
            for version in [&blurred, &sharp] {
                let photo = catalog::photo_on(&tx, version.id)?;
                let member: bool = tx.query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM ({members}) WHERE burst_id=?1 AND photo_id=?2)"),
                    params![stack_id, version.id], |r| r.get(0),
                )?;
                if !member || !photo.is_some_and(|p| p.content_revision == version.content_revision && p.path.is_file()) {
                    return Err("Снимок изменился или больше недоступен. Откройте серию заново.".into());
                }
                tx.execute(
                    &format!("DELETE FROM portrait_pairs WHERE (blurred_id=?1 OR sharp_id=?1)
                     AND id NOT IN (SELECT pp.id FROM portrait_pairs pp {CURRENT}
                         WHERE pp.blurred_id=?1 OR pp.sharp_id=?1)"),
                    [version.id],
                )?;
                let already_linked: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM portrait_pairs WHERE blurred_id=?1 OR sharp_id=?1)",
                    [version.id], |r| r.get(0),
                )?;
                if already_linked {
                    return Err("Один из файлов уже связан с другой версией портрета".into());
                }
            }
            tx.execute(
                "INSERT INTO portrait_pairs(blurred_id,sharp_id,blurred_revision,sharp_revision,preferred_id)
                 VALUES (?1,?2,?3,?4,?1)",
                params![blurred.id, sharp.id, blurred.content_revision, sharp.content_revision],
            )?;
        }
        Change::Prefer { pair_id, photo_id } => {
            if !catalog::photo_on(&tx, photo_id)?.is_some_and(|photo| photo.path.is_file()) {
                return Err("Выбранная версия недоступна".into());
            }
            if tx.execute(
                &format!("UPDATE portrait_pairs SET preferred_id=?1
                 WHERE id IN (SELECT pp.id FROM portrait_pairs pp {CURRENT}
                     WHERE pp.id=?2 AND ?1 IN (pp.blurred_id,pp.sharp_id))"),
                params![photo_id, pair_id],
            )? == 0 {
                return Err("Связь портретных версий изменилась".into());
            }
        }
        Change::Unlink { pair_id } => {
            tx.execute("DELETE FROM portrait_pairs WHERE id=?1", [pair_id])?;
        }
    }
    tx.commit()?;
    Ok(())
}
