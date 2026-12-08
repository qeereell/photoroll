//! Durable manual identities. Analysis rows may be deleted; anchors and decisions may not.
use photobase_core::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub fn initialize(db: &Connection) -> Result<()> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 3 {
        return Ok(());
    }
    if version == 2 {
        // SQLite makes a consistent backup, including a possible WAL, before changing manual data.
        let file: String = db.query_row(
            "SELECT file FROM pragma_database_list WHERE name='main'",
            [],
            |r| r.get(0),
        )?;
        let backup = format!("{file}.before-refinement-v2.sqlite");
        if !file.is_empty() && !Path::new(&backup).exists() {
            db.execute("VACUUM main INTO ?1", [&backup])?;
        }
        db.execute_batch("BEGIN IMMEDIATE; ALTER TABLE face_anchors ADD COLUMN not_face INTEGER NOT NULL DEFAULT 0; PRAGMA user_version=3; COMMIT;")?;
        return Ok(());
    }
    db.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE people(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,name_key TEXT NOT NULL,portrait_face INTEGER,portrait_crop TEXT,portrait_file TEXT,merged_into INTEGER);
      CREATE INDEX people_sort ON people(name COLLATE NOCASE,id) WHERE merged_into IS NULL;
      CREATE TABLE face_anchors(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT NOT NULL,content_revision INTEGER NOT NULL,size_bytes INTEGER NOT NULL,modified_ns TEXT NOT NULL,width INTEGER NOT NULL,height INTEGER NOT NULL,geometry TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 1,person_id INTEGER REFERENCES people(id),reconciled_to INTEGER,not_face INTEGER NOT NULL DEFAULT 0);
      CREATE INDEX anchor_path ON face_anchors(path,current);
      CREATE INDEX anchor_person ON face_anchors(person_id,current,path);
      CREATE TABLE face_bindings(path TEXT NOT NULL,ordinal INTEGER NOT NULL,anchor_id INTEGER NOT NULL REFERENCES face_anchors(id),PRIMARY KEY(path,ordinal));
      CREATE INDEX binding_anchor ON face_bindings(anchor_id);
      CREATE TABLE face_decisions(face_id INTEGER NOT NULL REFERENCES face_anchors(id),person_id INTEGER NOT NULL REFERENCES people(id),decision TEXT NOT NULL CHECK(decision IN ('confirmed','rejected','unsure')),PRIMARY KEY(face_id,person_id));
      CREATE INDEX decisions_person ON face_decisions(person_id,face_id);
      CREATE TABLE people_history(id INTEGER PRIMARY KEY,action TEXT NOT NULL,payload TEXT NOT NULL,at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
      INSERT INTO face_anchors(path,content_revision,size_bytes,modified_ns,width,height,geometry)
       SELECT v.path,a.content_revision,a.size_bytes,a.modified_ns,a.width,a.height,v.geometry FROM face_vectors v JOIN face_analyses a ON a.path=v.path ORDER BY v.path,v.ordinal;
      INSERT INTO face_bindings SELECT v.path,v.ordinal,MIN(n.id) FROM face_vectors v JOIN face_anchors n ON n.path=v.path AND n.geometry=v.geometry GROUP BY v.path,v.ordinal;
      PRAGMA user_version=3; COMMIT;")?;
    Ok(())
}

/// Reuse only an EXACT geometry and image revision match, never an ordinal match.
/// New geometry retains the old manual anchor as historical, awaiting explicit relinking.
pub fn sync(db: &Connection, path: &str) -> Result<()> {
    db.execute("UPDATE face_anchors SET current=0 WHERE path=?1", [path])?;
    db.execute("DELETE FROM face_bindings WHERE path=?1", [path])?;
    let mut statement=db.prepare("SELECT v.ordinal,v.geometry,a.content_revision,a.size_bytes,a.modified_ns,a.width,a.height FROM face_vectors v JOIN face_analyses a ON a.path=v.path WHERE v.path=?1 ORDER BY v.ordinal")?;
    let rows = statement.query_map([path], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, u32>(5)?,
            r.get::<_, u32>(6)?,
        ))
    })?;
    for row in rows {
        let (ordinal, geometry, revision, size, mtime, width, height) = row?;
        let id:Option<i64>=db.query_row("SELECT id FROM face_anchors WHERE path=?1 AND geometry=?2 AND content_revision=?3 AND size_bytes=?4 AND modified_ns=?5 AND width=?6 AND height=?7 ORDER BY id LIMIT 1",params![path,geometry,revision,size,mtime,width,height],|r|r.get(0)).optional()?;
        let id = if let Some(id) = id {
            db.execute("UPDATE face_anchors SET current=1 WHERE id=?1", [id])?;
            id
        } else {
            db.execute("INSERT INTO face_anchors(path,geometry,content_revision,size_bytes,modified_ns,width,height) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![path,geometry,revision,size,mtime,width,height])?;
            db.last_insert_rowid()
        };
        db.execute(
            "INSERT INTO face_bindings VALUES(?1,?2,?3)",
            params![path, ordinal, id],
        )?;
    }
    Ok(())
}

pub struct PeopleStore {
    db: Connection,
}
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub total: i64,
    pub offset: u64,
    pub items: Vec<T>,
}
#[derive(Debug, Serialize)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub photo_count: i64,
    pub portrait_face: Option<i64>,
    pub portrait_file: Option<String>,
    pub review_count: i64,
}
#[derive(Debug, Serialize)]
pub struct FaceItem {
    pub id: i64,
    pub photo_id: i64,
    pub path: String,
    pub content_revision: i64,
    pub width: u32,
    pub height: u32,
    pub bounds: [f32; 4],
    pub person_id: Option<i64>,
    pub person_name: Option<String>,
    pub current: bool,
    pub decision: Option<String>,
    pub score: Option<f32>,
    pub not_face: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaceCluster {
    pub id: usize,
    pub representative_face_id: i64,
    pub representative_photo_id: i64,
    pub representative_path: String,
    pub face_ids: Vec<i64>,
    pub photo_ids: Vec<i64>,
    pub count: usize,
    pub avg_score: f32,
}
#[derive(Debug, Serialize)]
pub struct Summary {
    pub photos: i64,
    pub analyzed: i64,
    pub unknown: i64,
    pub review: i64,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct FaceQuery {
    pub offset: u64,
    pub limit: u32,
    pub mode: String,
    pub person_id: Option<i64>,
    pub photo_id: Option<i64>,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Change {
    Create {
        name: String,
        face_id: Option<i64>,
    },
    Rename {
        person_id: i64,
        name: String,
    },
    Decide {
        face_id: i64,
        person_id: i64,
        decision: String,
    },
    Remove {
        face_id: i64,
    },
    Merge {
        source: i64,
        target: i64,
    },
    Relink {
        old_face: i64,
        new_face: i64,
    },
    Correct {
        face_id: i64,
        source: i64,
        target: Option<i64>,
        name: Option<String>,
    },
    BatchAssign {
        face_ids: Vec<i64>,
        person_id: Option<i64>,
        name: Option<String>,
    },
    NotFace {
        face_id: i64,
        value: bool,
    },
}

const LIVE:&str="n.current=1 AND n.content_revision=p.content_revision AND n.size_bytes=p.size_bytes AND n.modified_ns=p.modified_ns";
const AVAILABLE: &str =
    "EXISTS(SELECT 1 FROM catalog.root_files r WHERE r.photo_id=p.id AND r.available=1)";

fn face_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FaceItem> {
    let geometry: String = r.get(7)?;
    let face: crate::Face = serde_json::from_str(&geometry).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(FaceItem {
        id: r.get(0)?,
        photo_id: r.get(1)?,
        path: r.get(2)?,
        content_revision: r.get(3)?,
        width: r.get(4)?,
        height: r.get(5)?,
        current: r.get(6)?,
        bounds: face.bounds,
        person_id: r.get(8)?,
        person_name: r.get(11).unwrap_or(None),
        decision: r.get(9)?,
        score: None,
        not_face: r.get(10)?,
    })
}
impl PeopleStore {
    pub fn pinned(&self, token: &str) -> Result<Person> {
        let tx = self.db.unchecked_transaction()?;
        let id = tx.query_row("SELECT object_id FROM quick_pins WHERE token=?1", [token], |r| r.get(0))
            .optional()?.ok_or("Человек больше не закреплён")?;
        self.person(id)
    }
    pub fn person(&self, id: i64) -> Result<Person> {
        let mut statement=self.db.prepare(&format!("SELECT id,name,portrait_face,portrait_file,
        (SELECT COUNT(DISTINCT n.path) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.person_id=h.id AND {LIVE} AND {AVAILABLE}),
        (SELECT COUNT(*) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.id IN(SELECT id FROM face_anchors WHERE person_id=h.id UNION SELECT face_id FROM face_decisions WHERE person_id=h.id) AND n.reconciled_to IS NULL AND NOT({LIVE}))
        FROM people h WHERE id=?1 AND merged_into IS NULL"))?;
        Ok(statement.query_row([id], |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                portrait_face: r.get(2)?,
                portrait_file: r.get(3)?,
                photo_count: r.get(4)?,
                review_count: r.get(5)?,
            })
        })?)
    }
    pub fn open(database: &Path, catalog: &Path) -> Result<Self> {
        // This also migrates pre-existing ordinary analysis results, once, transactionally.
        drop(crate::store::FaceStore::open(database)?);
        let db = Connection::open(database)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        db.execute(
            "ATTACH DATABASE ?1 AS catalog",
            [catalog.to_string_lossy().as_ref()],
        )?;
        Ok(Self { db })
    }
    pub fn summary(&self) -> Result<Summary> {
        let count = |sql: &str| -> Result<i64> { Ok(self.db.query_row(sql, [], |r| r.get(0))?) };
        Ok(Summary{
            photos:count(&format!("SELECT COUNT(*) FROM catalog.photos p WHERE {AVAILABLE}"))?,
            analyzed:count(&format!("SELECT COUNT(*) FROM face_analyses a JOIN catalog.photos p ON p.path=a.path AND p.content_revision=a.content_revision AND p.size_bytes=a.size_bytes AND p.modified_ns=a.modified_ns WHERE {AVAILABLE}"))?,
            unknown:count(&format!("SELECT COUNT(*) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE {LIVE} AND {AVAILABLE} AND n.person_id IS NULL AND n.not_face=0"))?,
            review:count(&format!("SELECT COUNT(*) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE NOT({LIVE}) AND n.reconciled_to IS NULL AND (n.person_id IS NOT NULL OR n.not_face=1 OR EXISTS(SELECT 1 FROM face_decisions d WHERE d.face_id=n.id))"))?,
        })
    }
    pub fn people(&self, offset: u64, limit: u32, search: &str) -> Result<Page<Person>> {
        let pattern = format!(
            "%{}%",
            search
                .trim()
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let condition = "merged_into IS NULL AND name_key LIKE ?1 ESCAPE '\\'";
        let total = self.db.query_row(
            &format!("SELECT COUNT(*) FROM people WHERE {condition}"),
            [&pattern],
            |r| r.get(0),
        )?;
        let mut stmt=self.db.prepare(&format!("SELECT id,name,portrait_face,portrait_file,
          (SELECT COUNT(DISTINCT n.path) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.person_id=people.id AND {LIVE} AND {AVAILABLE}),
          (SELECT COUNT(*) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.id IN(SELECT id FROM face_anchors WHERE person_id=people.id UNION SELECT face_id FROM face_decisions WHERE person_id=people.id) AND n.reconciled_to IS NULL AND NOT({LIVE}))
          FROM people WHERE {condition} ORDER BY name COLLATE NOCASE,id LIMIT ?2 OFFSET ?3"))?;
        let items = stmt
            .query_map(
                params![pattern, limit.clamp(1, 100), i64::try_from(offset)?],
                |r| {
                    Ok(Person {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        portrait_face: r.get(2)?,
                        portrait_file: r.get(3)?,
                        photo_count: r.get(4)?,
                        review_count: r.get(5)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Page {
            total,
            offset,
            items,
        })
    }
    pub fn faces(&self, q: &FaceQuery) -> Result<Page<FaceItem>> {
        let mode=match q.mode.as_str(){
            "person"=>"n.person_id=?1 AND live", "review"=>"n.reconciled_to IS NULL AND (n.person_id IS NOT NULL OR n.not_face=1 OR EXISTS(SELECT 1 FROM face_decisions z WHERE z.face_id=n.id AND (?1 IS NULL OR z.person_id=?1))) AND NOT(live)",
            "unsure"=>"d.decision='unsure' AND live", "rejected"=>"d.decision='rejected' AND live",
            "photo"=>"p.id=?2 AND live", "not_face"=>"n.not_face=1 AND live", _=>"n.person_id IS NULL AND n.not_face=0 AND live",
        };
        let base=format!("FROM face_anchors n JOIN catalog.photos p ON p.path=n.path LEFT JOIN people h ON h.id=n.person_id LEFT JOIN face_decisions d ON d.face_id=n.id AND d.person_id=?1 WHERE {} AND (?1 IS NULL OR ?3!='review' OR n.person_id=?1 OR EXISTS(SELECT 1 FROM face_decisions z WHERE z.face_id=n.id AND z.person_id=?1))",mode.replace("live",&format!("({LIVE})")));
        let total = self.db.query_row(
            &format!("SELECT COUNT(*) {base}"),
            params![q.person_id, q.photo_id, q.mode],
            |r| r.get(0),
        )?;
        let mut stmt=self.db.prepare(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,d.decision,n.not_face,h.name {base} ORDER BY n.id LIMIT ?4 OFFSET ?5"))?;
        let items = stmt
            .query_map(
                params![
                    q.person_id,
                    q.photo_id,
                    q.mode,
                    q.limit.clamp(1, 100),
                    i64::try_from(q.offset)?
                ],
                face_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Page {
            total,
            offset: q.offset,
            items,
        })
    }
    pub fn face(&self, id: i64) -> Result<FaceItem> {
        Ok(self.db.query_row(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,NULL,n.not_face,h.name FROM face_anchors n JOIN catalog.photos p ON p.path=n.path LEFT JOIN people h ON h.id=n.person_id WHERE n.id=?1"),[id],face_row)?)
    }
    pub fn change(&mut self, change: Change) -> Result<Option<i64>> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let active = |id: i64| -> Result<()> {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM people WHERE id=?1 AND merged_into IS NULL)",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err("Человек больше недоступен. Обновите список.".into());
            }
            Ok(())
        };
        let live = |id: i64| -> Result<()> {
            if !tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.id=?1 AND {LIVE})"),[id],|r|r.get::<_,bool>(0))?{return Err("Результат анализа изменился. Выберите лицо заново.".into());}
            Ok(())
        };
        let name = |s: String| -> Result<String> {
            let s = s.trim();
            if s.is_empty() || s.chars().count() > 120 {
                return Err("Введите имя длиной от 1 до 120 символов.".into());
            }
            Ok(s.to_owned())
        };
        let mut result = None;
        let history = format!("{change:?}");
        match change {
            Change::Correct {
                face_id,
                source,
                target,
                name: new_name,
            } => {
                active(source)?;
                live(face_id)?;
                if target == Some(source) || (target.is_some() && new_name.is_some()) {
                    return Err("Выберите другого человека или создайте нового.".into());
                }
                // Reject stale dialogs rather than silently moving someone else's new assignment.
                let owner: Option<i64> = tx.query_row(
                    "SELECT person_id FROM face_anchors WHERE id=?1",
                    [face_id],
                    |r| r.get(0),
                )?;
                if owner.is_some() && owner != Some(source) {
                    return Err("Лицо уже назначено. Обновите список.".into());
                }
                let target = if let Some(s) = new_name {
                    let n = name(s)?;
                    tx.execute(
                        "INSERT INTO people(name,name_key) VALUES(?1,?2)",
                        params![n, n.to_lowercase()],
                    )?;
                    Some(tx.last_insert_rowid())
                } else {
                    target
                };
                if let Some(target) = target {
                    active(target)?;
                }
                tx.execute("INSERT INTO face_decisions VALUES(?1,?2,'rejected') ON CONFLICT(face_id,person_id) DO UPDATE SET decision='rejected'", params![face_id,source])?;
                tx.execute(
                    "UPDATE face_anchors SET person_id=NULL WHERE id=?1 AND person_id=?2",
                    params![face_id, source],
                )?;
                if let Some(target) = target {
                    assign(&tx, face_id, target)?;
                    result = Some(target);
                }
            }
            Change::NotFace { face_id, value } => {
                live(face_id)?;
                if value {
                    tx.execute("INSERT INTO face_decisions SELECT id,person_id,'rejected' FROM face_anchors WHERE id=?1 AND person_id IS NOT NULL ON CONFLICT(face_id,person_id) DO UPDATE SET decision='rejected'", [face_id])?;
                    tx.execute(
                        "UPDATE face_anchors SET person_id=NULL,not_face=1 WHERE id=?1",
                        [face_id],
                    )?;
                } else {
                    tx.execute("UPDATE face_anchors SET not_face=0 WHERE id=?1", [face_id])?;
                }
            }
            Change::Create { name: s, face_id } => {
                if let Some(id) = face_id {
                    live(id)?;
                }
                let n = name(s)?;
                tx.execute(
                    "INSERT INTO people(name,name_key) VALUES(?1,?2)",
                    params![n, n.to_lowercase()],
                )?;
                let id = tx.last_insert_rowid();
                if let Some(face) = face_id {
                    assign(&tx, face, id)?;
                }
                result = Some(id);
            }
            Change::Rename { person_id, name: s } => {
                active(person_id)?;
                let n = name(s)?;
                tx.execute(
                    "UPDATE people SET name=?2,name_key=?3 WHERE id=?1",
                    params![person_id, n, n.to_lowercase()],
                )?;
            }
            Change::Decide {
                face_id,
                person_id,
                decision,
            } => {
                active(person_id)?;
                live(face_id)?;
                if !["confirmed", "rejected", "unsure"].contains(&decision.as_str()) {
                    return Err("Неизвестное решение".into());
                }
                if decision == "confirmed" {
                    assign(&tx, face_id, person_id)?;
                } else {
                    tx.execute("INSERT INTO face_decisions VALUES(?1,?2,?3) ON CONFLICT(face_id,person_id) DO UPDATE SET decision=excluded.decision",params![face_id,person_id,decision])?;
                    tx.execute(
                        "UPDATE face_anchors SET person_id=NULL WHERE id=?1 AND person_id=?2",
                        params![face_id, person_id],
                    )?;
                }
            }
            Change::BatchAssign {
                face_ids,
                person_id,
                name: new_name,
            } => {
                let target = if let Some(id) = person_id {
                    active(id)?;
                    id
                } else if let Some(s) = new_name {
                    let n = name(s)?;
                    let existing: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM people WHERE name_key=?1 AND merged_into IS NULL",
                            [n.to_lowercase()],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(id) = existing {
                        id
                    } else {
                        tx.execute(
                            "INSERT INTO people(name,name_key) VALUES(?1,?2)",
                            params![n, n.to_lowercase()],
                        )?;
                        tx.last_insert_rowid()
                    }
                } else {
                    return Err("Укажите человека или имя.".into());
                };
                for &face in &face_ids {
                    if live(face).is_ok() {
                        assign(&tx, face, target)?;
                    }
                }
                result = Some(target);
            }
            Change::Remove { face_id } => {
                let person: Option<i64> = tx.query_row(
                    "SELECT person_id FROM face_anchors WHERE id=?1",
                    [face_id],
                    |r| r.get(0),
                )?;
                if let Some(person) = person {
                    tx.execute("INSERT INTO face_decisions VALUES(?1,?2,'rejected') ON CONFLICT(face_id,person_id) DO UPDATE SET decision='rejected'",params![face_id,person])?;
                }
                let current:bool=tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.id=?1 AND {LIVE})"),[face_id],|r|r.get(0))?;
                tx.execute("UPDATE face_anchors SET person_id=NULL,reconciled_to=CASE WHEN ?2 THEN reconciled_to ELSE id END WHERE id=?1",params![face_id,current])?;
            }
            Change::Merge { source, target } => {
                active(source)?;
                active(target)?;
                if source == target {
                    return Err("Выберите другого человека.".into());
                }
                tx.execute(
                    "UPDATE face_anchors SET person_id=?2 WHERE person_id=?1",
                    params![source, target],
                )?;
                // Confirmed membership wins. Conflicting historical negatives remain in the audit log.
                tx.execute("INSERT INTO face_decisions SELECT face_id,?2,decision FROM face_decisions WHERE person_id=?1 ON CONFLICT(face_id,person_id) DO NOTHING",params![source,target])?;
                tx.execute("UPDATE face_decisions SET decision='confirmed' WHERE person_id=?1 AND face_id IN(SELECT id FROM face_anchors WHERE person_id=?1)",[target])?;
                tx.execute("UPDATE people SET portrait_face=(SELECT portrait_face FROM people WHERE id=?1),portrait_crop=(SELECT portrait_crop FROM people WHERE id=?1),portrait_file=(SELECT portrait_file FROM people WHERE id=?1) WHERE id=?2 AND portrait_face IS NULL",params![source,target])?;
                tx.execute(
                    "UPDATE people SET merged_into=?2 WHERE id=?1",
                    params![source, target],
                )?;
                result = Some(target);
            }
            Change::Relink { old_face, new_face } => {
                live(new_face)?;
                let (old_path,person):(String,Option<i64>)=tx.query_row(&format!("SELECT n.path,n.person_id FROM face_anchors n JOIN catalog.photos p ON p.path=n.path WHERE n.id=?1 AND NOT({LIVE})"),[old_face],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let new_path: String = tx.query_row(
                    "SELECT path FROM face_anchors WHERE id=?1 AND person_id IS NULL",
                    [new_face],
                    |r| r.get(0),
                )?;
                if old_path != new_path {
                    return Err("Выберите лицо на том же снимке.".into());
                }
                if let Some(person) = person {
                    active(person)?;
                    assign(&tx, new_face, person)?;
                }
                tx.execute("UPDATE face_anchors SET not_face=(SELECT not_face FROM face_anchors WHERE id=?1) WHERE id=?2",params![old_face,new_face])?;
                tx.execute("INSERT INTO face_decisions SELECT ?2,person_id,decision FROM face_decisions WHERE face_id=?1 ON CONFLICT(face_id,person_id) DO NOTHING",params![old_face,new_face])?;
                tx.execute(
                    "UPDATE face_anchors SET person_id=NULL,reconciled_to=?2 WHERE id=?1",
                    params![old_face, new_face],
                )?;
                tx.execute(
                    "UPDATE people SET portrait_face=?2 WHERE portrait_face=?1",
                    params![old_face, new_face],
                )?;
            }
        }
        // A removed or moved portrait must never keep illustrating the wrong person.
        tx.execute("UPDATE people SET portrait_face=NULL,portrait_crop=NULL,portrait_file=NULL WHERE portrait_face IS NOT NULL AND NOT EXISTS(SELECT 1 FROM face_anchors n WHERE n.id=people.portrait_face AND n.person_id=people.id)",[])?;
        tx.execute(
            "INSERT INTO people_history(action,payload) VALUES('manual',?1)",
            [history],
        )?;
        tx.commit()?;
        Ok(result)
    }
    /// A snapshot streams this person's positives into one centroid (128 floats), then
    /// reads at most 64 negatives and 1024 unknowns. No archive-wide pairwise search.
    pub fn suggestions(&self, person: i64, after: i64) -> Result<Suggestions> {
        self.suggestions_with_options(person, after, false)
    }
    pub fn suggestions_with_options(
        &self,
        person: i64,
        after: i64,
        include_weak: bool,
    ) -> Result<Suggestions> {
        let tx = self.db.unchecked_transaction()?;
        let reference_join = format!("FROM face_anchors n JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path WHERE n.person_id=?1 AND n.not_face=0 AND {LIVE} AND {AVAILABLE} AND v.embedding IS NOT NULL");
        // Embeddings from different model versions must never share a profile.
        let pipeline: Option<String> = tx
            .query_row(
                &format!("SELECT a.pipeline_key {reference_join} ORDER BY n.id DESC LIMIT 1"),
                [person],
                |r| r.get(0),
            )
            .optional()?;
        let mut output = Suggestions {
            items: vec![],
            next: None,
            examined: 0,
            reference_count: 0,
            negative_count: 0,
            eligible: 0,
            minimum_score: SFACE_REVIEW_FLOOR,
            pipeline: pipeline.clone(),
        };
        let Some(pipeline) = pipeline else {
            return Ok(output);
        };
        let mut sum = [0f64; 128];
        let mut refs = tx.prepare(&format!(
            "SELECT v.embedding {reference_join} AND a.pipeline_key=?2"
        ))?;
        for row in refs.query_map(params![person, pipeline], |r| r.get::<_, Vec<u8>>(0))? {
            if let Some(vector) = decode_vector(&row?) {
                for (s, v) in sum.iter_mut().zip(vector) {
                    *s += f64::from(v);
                }
                output.reference_count += 1;
            }
        }
        let norm = sum.iter().map(|v| v * v).sum::<f64>().sqrt();
        if norm <= f64::EPSILON {
            return Ok(output);
        }
        let center: Vec<u8> = sum
            .iter()
            .flat_map(|v| ((*v / norm) as f32).to_le_bytes())
            .collect();
        let mut negatives=tx.prepare(&format!("SELECT v.embedding FROM face_decisions d JOIN face_anchors n ON n.id=d.face_id JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path WHERE d.person_id=?1 AND d.decision='rejected' AND {LIVE} AND {AVAILABLE} AND a.pipeline_key=?2 AND v.embedding IS NOT NULL ORDER BY n.id DESC LIMIT 64"))?;
        let negatives = negatives
            .query_map(params![person, pipeline], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        output.negative_count = negatives.len() as u32;
        let mut stmt=tx.prepare(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,NULL,n.not_face,NULL,v.embedding FROM face_anchors n JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path WHERE n.id>?2 AND n.person_id IS NULL AND n.not_face=0 AND {LIVE} AND {AVAILABLE} AND a.pipeline_key=?3 AND v.embedding IS NOT NULL AND NOT EXISTS(SELECT 1 FROM face_decisions d WHERE d.face_id=n.id AND d.person_id=?1) AND NOT EXISTS(SELECT 1 FROM face_anchors old JOIN face_decisions od ON od.face_id=old.id WHERE old.path=n.path AND old.reconciled_to IS NULL AND old.current=0 AND od.person_id=?1) ORDER BY n.id LIMIT 1024"))?;
        let mut ranked = Vec::new();
        let mut last = after;
        for row in stmt.query_map(params![person, after, pipeline], |r| {
            Ok((face_row(r)?, r.get::<_, Vec<u8>>(12)?))
        })? {
            let (mut face, bytes) = row?;
            last = face.id;
            output.examined += 1;
            if decode_vector(&bytes).is_none() {
                continue;
            }
            let Some(score) = cosine(&center, &bytes) else {
                continue;
            };
            let negative = negatives
                .iter()
                .filter_map(|v| cosine(v, &bytes))
                .max_by(f32::total_cmp)
                .unwrap_or(-1.);
            let margin = score - negative.max(SFACE_REVIEW_FLOOR);
            let eligible = score >= SFACE_REVIEW_FLOOR && score > negative;
            if eligible {
                output.eligible += 1;
            }
            if eligible || include_weak {
                face.score = Some(score);
                ranked.push((eligible, margin, face));
                // Keep only the best twelve; even candidate FaceItems do not accumulate.
                ranked.sort_by(|a, b| {
                    b.0.cmp(&a.0)
                        .then_with(|| b.1.total_cmp(&a.1))
                        .then_with(|| a.2.id.cmp(&b.2.id))
                });
                ranked.truncate(12);
            }
        }
        output.next = if output.examined == 1024 {
            Some(last)
        } else {
            None
        };
        output.items = ranked.into_iter().map(|(_, _, f)| f).collect();
        Ok(output)
    }
    pub fn portrait(&mut self, person: i64, face: i64, crop: [f32; 4], file: &Path) -> Result<()> {
        validate_crop(crop)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let valid:bool=tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM face_anchors n JOIN catalog.photos p ON p.path=n.path JOIN people h ON h.id=n.person_id WHERE n.id=?1 AND n.person_id=?2 AND h.merged_into IS NULL AND {LIVE})"),params![face,person],|r|r.get(0))?;
        if !valid {
            return Err("Портрет можно выбрать только из актуальной ленты этого человека.".into());
        }
        tx.execute(
            "UPDATE people SET portrait_face=?2,portrait_crop=?3,portrait_file=?4 WHERE id=?1",
            params![
                person,
                face,
                serde_json::to_string(&crop)?,
                file.to_string_lossy()
            ],
        )?;
        tx.execute(
            "INSERT INTO people_history(action,payload) VALUES('portrait',?1)",
            [format!("{person}:{face}:{crop:?}")],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn clusters(&self, threshold: f32) -> Result<Vec<FaceCluster>> {
        let threshold = threshold.clamp(0.4, 0.95);
        let tx = self.db.unchecked_transaction()?;
        let query = format!(
            "SELECT n.id, p.id, n.path, v.embedding \
             FROM face_anchors n \
             JOIN catalog.photos p ON p.path = n.path \
             JOIN face_bindings b ON b.anchor_id = n.id \
             JOIN face_vectors v ON v.path = b.path AND v.ordinal = b.ordinal \
             WHERE n.person_id IS NULL AND n.not_face = 0 AND ({LIVE}) AND ({AVAILABLE}) AND v.embedding IS NOT NULL \
             ORDER BY n.id ASC"
        );
        let mut stmt = tx.prepare(&query)?;

        struct Draft {
            centroid: [f64; 128],
            representative_face_id: i64,
            representative_photo_id: i64,
            representative_path: String,
            face_ids: Vec<i64>,
            photo_ids: Vec<i64>,
            total_sim: f32,
        }

        let mut drafts: Vec<Draft> = Vec::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
            ))
        })?;

        for row in rows {
            let (face_id, photo_id, path, blob) = row?;
            let Some(vec) = decode_vector(&blob) else {
                continue;
            };

            let mut best_idx = None;
            let mut best_sim = -1.0f32;

            for (idx, draft) in drafts.iter().enumerate() {
                let sim: f64 = draft
                    .centroid
                    .iter()
                    .zip(&vec)
                    .map(|(c, v)| c * f64::from(*v))
                    .sum();
                let sim = sim as f32;
                if sim > best_sim {
                    best_sim = sim;
                    best_idx = Some(idx);
                }
            }

            if let Some(idx) = best_idx.filter(|_| best_sim >= threshold) {
                let draft = &mut drafts[idx];
                draft.face_ids.push(face_id);
                if !draft.photo_ids.contains(&photo_id) {
                    draft.photo_ids.push(photo_id);
                }
                draft.total_sim += best_sim;
                let count = draft.face_ids.len() as f64;
                for (c, v) in draft.centroid.iter_mut().zip(&vec) {
                    *c = (*c * (count - 1.0) + f64::from(*v)) / count;
                }
                let norm = draft.centroid.iter().map(|v| v * v).sum::<f64>().sqrt();
                if norm > f64::EPSILON {
                    for v in &mut draft.centroid {
                        *v /= norm;
                    }
                }
            } else {
                let mut centroid = [0.0f64; 128];
                for (c, v) in centroid.iter_mut().zip(&vec) {
                    *c = f64::from(*v);
                }
                drafts.push(Draft {
                    centroid,
                    representative_face_id: face_id,
                    representative_photo_id: photo_id,
                    representative_path: path,
                    face_ids: vec![face_id],
                    photo_ids: vec![photo_id],
                    total_sim: 1.0,
                });
            }
        }

        // Sort clusters: larger clusters first
        drafts.sort_by_key(|a| std::cmp::Reverse(a.face_ids.len()));

        let clusters = drafts
            .into_iter()
            .enumerate()
            .map(|(id, draft)| {
                let count = draft.face_ids.len();
                let avg_score = if count > 1 {
                    draft.total_sim / (count as f32)
                } else {
                    1.0
                };
                FaceCluster {
                    id: id + 1,
                    representative_face_id: draft.representative_face_id,
                    representative_photo_id: draft.representative_photo_id,
                    representative_path: draft.representative_path,
                    face_ids: draft.face_ids,
                    photo_ids: draft.photo_ids,
                    count,
                    avg_score,
                }
            })
            .collect();

        Ok(clusters)
    }
}
#[derive(Debug, Serialize)]
pub struct Suggestions {
    pub items: Vec<FaceItem>,
    pub next: Option<i64>,
    pub examined: u32,
    pub reference_count: u32,
    pub negative_count: u32,
    pub eligible: u32,
    pub minimum_score: f32,
    pub pipeline: Option<String>,
}
// OpenCV's published SFace LFW operating point. A provisional review filter,
// NOT a calibrated probability, archive-wide guarantee, or auto-assignment rule.
const SFACE_REVIEW_FLOOR: f32 = 0.363;
fn decode_vector(bytes: &[u8]) -> Option<[f32; 128]> {
    if bytes.len() != 512 {
        return None;
    }
    let mut v = [0.; 128];
    for (out, chunk) in v.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *out = f32::from_le_bytes(*chunk);
    }
    let norm = v.iter().map(|v| v * v).sum::<f32>();
    (v.iter().all(|v| v.is_finite()) && (norm - 1.).abs() < 0.001).then_some(v)
}
fn assign(db: &Connection, face: i64, person: i64) -> Result<()> {
    let old: Option<i64> = db.query_row(
        "SELECT person_id FROM face_anchors WHERE id=?1",
        [face],
        |r| r.get(0),
    )?;
    if let Some(old) = old.filter(|old| *old != person) {
        db.execute("INSERT INTO face_decisions VALUES(?1,?2,'rejected') ON CONFLICT(face_id,person_id) DO UPDATE SET decision='rejected'",params![face,old])?;
    }
    db.execute(
        "UPDATE face_anchors SET person_id=?2,not_face=0 WHERE id=?1",
        params![face, person],
    )?;
    db.execute(
        "UPDATE people SET portrait_face=?2 WHERE id=?1 AND portrait_face IS NULL",
        params![person, face],
    )?;
    db.execute("INSERT INTO face_decisions VALUES(?1,?2,'confirmed') ON CONFLICT(face_id,person_id) DO UPDATE SET decision='confirmed'",params![face,person])?;
    Ok(())
}
fn cosine(a: &[u8], b: &[u8]) -> Option<f32> {
    if a.len() != 512 || b.len() != 512 {
        return None;
    }
    let value = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .map(|(a, b)| f32::from_le_bytes(*a) * f32::from_le_bytes(*b))
        .sum::<f32>();
    value.is_finite().then_some(value)
}
pub fn validate_crop(c: [f32; 4]) -> Result<()> {
    if c.iter().any(|v| !v.is_finite())
        || c[0] < 0.
        || c[1] < 0.
        || c[2] <= 0.
        || c[3] <= 0.
        || c[0] + c[2] > 1.00001
        || c[1] + c[3] > 1.00001
    {
        return Err("Некорректная область портрета".into());
    }
    Ok(())
}
pub fn default_crop(face: &FaceItem) -> [f32; 4] {
    let [x, y, w, h] = face.bounds;
    let width = face.width as f32;
    let height = face.height as f32;
    let side = (w.max(h) * 1.25).min(width).min(height).max(1.);
    [
        ((x + w / 2. - side / 2.).max(0.).min(width - side)) / width,
        ((y + h / 2. - side / 2.).max(0.).min(height - side)) / height,
        side / width,
        side / height,
    ]
}
/// Source and detector input are both EXIF-oriented media previews; normalized crop
/// maps between their actual dimensions without applying orientation a second time.
pub fn render_face(
    store: &PeopleStore,
    catalog: &Path,
    cache: &Path,
    id: i64,
    crop: Option<[f32; 4]>,
) -> Result<PathBuf> {
    let face = store.face(id)?;
    let crop = crop.unwrap_or_else(|| default_crop(&face));
    validate_crop(crop)?;
    let folder = cache.join("faces");
    std::fs::create_dir_all(&folder)?;
    use sha2::{Digest, Sha256};
    let key = format!("{id}:{}:{}:{:?}:{crop:?}", face.path, face.content_revision, face.bounds);
    let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    let output = folder.join(format!("{hash}.jpg"));
    // Previously materialized crops survive unavailable originals and reanalysis.
    if output.is_file() {
        return Ok(output);
    }
    if !face.current {
        return Err("Лицо требует сверки после изменения анализа или снимка.".into());
    }
    let (image, _) = photobase_media::decode_image(catalog, face.photo_id, 2048)?;
    let w = image.width();
    let h = image.height();
    let x = ((crop[0] * w as f32).floor() as u32).min(w - 1);
    let y = ((crop[1] * h as f32).floor() as u32).min(h - 1);
    let cw = ((crop[2] * w as f32).round() as u32).max(1).min(w - x);
    let ch = ((crop[3] * h as f32).round() as u32).max(1).min(h - y);
    let image =
        image
            .crop_imm(x, y, cw, ch)
            .resize_exact(256, 256, image::imageops::FilterType::Triangle);
    // Unique output publication; never touch an original.
    static NEXT_WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT_WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = folder.join(format!("{hash}.{}.{sequence}.tmp", std::process::id()));
    image.save_with_format(&temp, image::ImageFormat::Jpeg)?;
    if let Err(e) = std::fs::rename(&temp, &output) {
        let _ = std::fs::remove_file(temp);
        if !output.is_file() {
            return Err(e.into());
        }
    }
    Ok(output)
}
