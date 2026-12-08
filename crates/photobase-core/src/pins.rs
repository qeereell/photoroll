//! Each pin lives in the same database as its owner. Tokens identify a specific
//! shortcut even across database resets or reuse of an event's numeric ID.
use crate::{events, Result};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Person,
    Event,
}

#[derive(Serialize)]
pub struct Pin {
    pub kind: Kind,
    pub token: String,
    pub id: i64,
    pub name: String,
    pub image_id: Option<i64>,
    pub portrait_file: Option<String>,
}

fn open(catalog: &Path, kind: Kind) -> Result<Connection> {
    let db = match kind {
        Kind::Event => events::open(catalog)?,
        Kind::Person => Connection::open_with_flags(
            catalog.with_file_name("faces.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?,
    };
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS quick_pins(
        object_id INTEGER PRIMARY KEY, token TEXT NOT NULL UNIQUE DEFAULT(lower(hex(randomblob(16)))),
        position INTEGER NOT NULL);")?;
    match kind {
        Kind::Event => db.execute_batch("CREATE TRIGGER IF NOT EXISTS forget_event_pin AFTER DELETE ON events
            BEGIN DELETE FROM quick_pins WHERE object_id=OLD.id; END;")?,
        Kind::Person => db.execute_batch("CREATE TRIGGER IF NOT EXISTS merge_person_pin AFTER UPDATE OF merged_into ON people
            WHEN NEW.merged_into IS NOT NULL BEGIN
            DELETE FROM quick_pins WHERE object_id=NEW.id AND EXISTS(SELECT 1 FROM quick_pins WHERE object_id=NEW.merged_into);
            UPDATE quick_pins SET object_id=NEW.merged_into WHERE object_id=NEW.id; END;
            CREATE TRIGGER IF NOT EXISTS forget_person_pin AFTER DELETE ON people
            BEGIN DELETE FROM quick_pins WHERE object_id=OLD.id; END;")?,
    }
    Ok(db)
}

pub fn list(catalog: &Path, kind: Kind) -> Result<Vec<Pin>> {
    let db = open(catalog, kind)?;
    let sql = match kind {
        Kind::Person => {
            "SELECT q.token,p.id,p.name,p.portrait_face,p.portrait_file FROM quick_pins q
            JOIN people p ON p.id=q.object_id WHERE p.merged_into IS NULL ORDER BY q.position,p.id"
        }
        Kind::Event => {
            "SELECT q.token,e.id,e.name,e.cover_photo_id,NULL FROM quick_pins q
            JOIN events e ON e.id=q.object_id ORDER BY q.position,e.id"
        }
    };
    let mut stmt = db.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(Pin {
            kind,
            token: r.get(0)?,
            id: r.get(1)?,
            name: r.get(2)?,
            image_id: r.get(3)?,
            portrait_file: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Change {
    Add { id: i64 },
    Remove { token: String },
    Move { token: String, target: String },
}

pub fn change(catalog: &Path, kind: Kind, change: Change) -> Result<()> {
    let mut db = open(catalog, kind)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match change {
        Change::Add { id } => {
            let sql = match kind {
                Kind::Person => {
                    "SELECT EXISTS(SELECT 1 FROM people WHERE id=?1 AND merged_into IS NULL)"
                }
                Kind::Event => "SELECT EXISTS(SELECT 1 FROM events WHERE id=?1)",
            };
            if !tx.query_row(sql, [id], |r| r.get::<_, bool>(0))? {
                return Err("Объект больше недоступен".into());
            }
            tx.execute("INSERT INTO quick_pins(object_id,position) SELECT ?1,COALESCE(MAX(position)+1,0) FROM quick_pins
                WHERE true ON CONFLICT(object_id) DO NOTHING",[id])?;
        }
        Change::Remove { token } => {
            tx.execute("DELETE FROM quick_pins WHERE token=?1", [token])?;
        }
        Change::Move { token, target } => {
            let pos = |key: &str| {
                tx.query_row(
                    "SELECT position FROM quick_pins WHERE token=?1",
                    [key],
                    |r| r.get::<_, i64>(0),
                )
            };
            let (from, to) = (pos(&token)?, pos(&target)?);
            if from < to {
                tx.execute(
                    "UPDATE quick_pins SET position=position-1 WHERE position>?1 AND position<=?2",
                    params![from, to],
                )?;
            } else {
                tx.execute(
                    "UPDATE quick_pins SET position=position+1 WHERE position>=?1 AND position<?2",
                    params![to, from],
                )?;
            }
            tx.execute(
                "UPDATE quick_pins SET position=?2 WHERE token=?1",
                params![token, to],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}
