//! Durable manual identities. Analysis rows may be deleted; anchors and decisions may not.
use photobase_core::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub fn initialize(db: &Connection) -> Result<()> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 3 {
        return initialize_batches(db);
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
        return initialize_batches(db);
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
    initialize_batches(db)
}

fn initialize_batches(db: &Connection) -> Result<()> {
    // Additive schema: older installations can still read the same assignments.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS people_batches(
        id INTEGER PRIMARY KEY AUTOINCREMENT, person_id INTEGER NOT NULL,
        created_name TEXT, face_count INTEGER NOT NULL, undone INTEGER NOT NULL DEFAULT 0);
      CREATE TABLE IF NOT EXISTS people_batch_faces(
        face_id INTEGER PRIMARY KEY, batch_id INTEGER NOT NULL, direct INTEGER NOT NULL);
      CREATE INDEX IF NOT EXISTS people_batch_members ON people_batch_faces(batch_id);
      CREATE TABLE IF NOT EXISTS mosaic_rejections(
        face_id INTEGER NOT NULL, person_id INTEGER NOT NULL, PRIMARY KEY(face_id,person_id));
      CREATE INDEX IF NOT EXISTS mosaic_rejections_person ON mosaic_rejections(person_id,face_id);
      CREATE TRIGGER IF NOT EXISTS clear_mosaic_rejection_on_decision
      AFTER UPDATE OF decision ON face_decisions
      BEGIN DELETE FROM mosaic_rejections WHERE face_id=OLD.face_id AND person_id=OLD.person_id; END;
      CREATE TRIGGER IF NOT EXISTS clear_mosaic_rejection_on_delete
      AFTER DELETE ON face_decisions
      BEGIN DELETE FROM mosaic_rejections WHERE face_id=OLD.face_id AND person_id=OLD.person_id; END;
      CREATE TRIGGER IF NOT EXISTS invalidate_people_batch_face
      AFTER UPDATE OF person_id,not_face,reconciled_to ON face_anchors
      BEGIN DELETE FROM people_batch_faces WHERE face_id=OLD.id; END;",
    )?;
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
    pub reference: bool,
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
    pub members: Vec<ReviewMember>,
    pub candidate: Option<NamedMatch>,
    pub mixed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedMatch {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct ClusterOverview {
    pub profiles: Vec<ProfileGroup>,
    pub groups: Vec<FaceCluster>,
}

#[derive(Debug, Serialize)]
pub struct ProfileGroup {
    pub person: NamedMatch,
    pub representative_face_id: i64,
    pub face_count: usize,
    pub photo_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewMember {
    pub face_id: i64,
    pub photo_id: i64,
    pub path: String,
    pub candidate_id: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PhotoMatch {
    pub candidate: Option<NamedMatch>,
    pub extras: Vec<ReviewMember>,
}

#[derive(Debug, Serialize)]
pub struct PeopleBatch {
    pub id: i64,
    pub photo_count: i64,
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
        #[serde(default)]
        direct_face_id: Option<i64>,
    },
    ApplyProfileSuggestion {
        profile_id: i64,
        person_id: i64,
        face_ids: Vec<i64>,
        rejected_face_ids: Vec<i64>,
    },
    ClearRejection {
        face_id: i64,
        person_id: i64,
    },
    UndoBatch {
        batch_id: i64,
    },
    RejectHint {
        face_id: i64,
        person_id: i64,
    },
    ConfirmAssigned {
        face_id: i64,
        person_id: i64,
    },
    NameFace {
        face_id: i64,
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
const REFERENCE: &str = "EXISTS(SELECT 1 FROM face_decisions confirmed WHERE confirmed.face_id=n.id AND confirmed.person_id=n.person_id AND confirmed.decision='confirmed')";
const EXACT_REJECTION: &str = "EXISTS(SELECT 1 FROM mosaic_rejections m WHERE m.face_id=d.face_id AND m.person_id=d.person_id)";

#[derive(Clone, Debug, Serialize)]
pub struct SuggestionRefresh {
    pub person_id: i64,
    pub revision: i64,
    pub new_photo_count: usize,
}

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
        reference: r.get(13)?,
    })
}
impl PeopleStore {
    pub fn pinned(&self, token: &str) -> Result<Person> {
        let tx = self.db.unchecked_transaction()?;
        let id = tx
            .query_row(
                "SELECT object_id FROM quick_pins WHERE token=?1",
                [token],
                |r| r.get(0),
            )
            .optional()?
            .ok_or("Человек больше не закреплён")?;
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
        let mut stmt=self.db.prepare(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,d.decision,n.not_face,h.name,NULL,({REFERENCE}) {base} ORDER BY n.id LIMIT ?4 OFFSET ?5"))?;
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
        Self::read_face(&self.db, id)
    }
    fn read_face(db: &Connection, id: i64) -> Result<FaceItem> {
        Ok(db.query_row(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,NULL,n.not_face,h.name,NULL,({REFERENCE}) FROM face_anchors n JOIN catalog.photos p ON p.path=n.path LEFT JOIN people h ON h.id=n.person_id WHERE n.id=?1"),[id],face_row)?)
    }
    pub fn change(&mut self, change: Change) -> Result<Option<i64>> {
        self.apply_change(change, false).map(|(id, _)| id)
    }
    pub fn change_with_refresh(&mut self, change: Change) -> Result<(Option<i64>, Option<SuggestionRefresh>)> {
        self.apply_change(change, true)
    }
    fn apply_change(&mut self, change: Change, refresh: bool) -> Result<(Option<i64>, Option<SuggestionRefresh>)> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let active = |id| active_person(&tx, id);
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
        let personal_reference = if refresh {
            match &change {
                Change::Decide { face_id, person_id, decision } if decision == "confirmed" => Some((*face_id, Some(*person_id))),
                Change::ConfirmAssigned {face_id, person_id} => Some((*face_id, Some(*person_id))),
                Change::Create {face_id: Some(face_id), ..} => Some((*face_id, None)),
                Change::BatchAssign {direct_face_id: Some(face_id), person_id, ..}
                | Change::NameFace {face_id, person_id, ..} => Some((*face_id, *person_id)),
                Change::Correct {face_id, target, name, ..} if target.is_some() || name.is_some() => Some((*face_id, *target)),
                Change::Relink {old_face, new_face} => tx.query_row("SELECT person_id FROM face_anchors WHERE id=?1", [old_face], |r| r.get::<_,Option<i64>>(0))
                    .optional()?.flatten().map(|person| (*new_face, Some(person))),
                _ => None,
            }
        } else { None };
        let mut previous_photos = HashSet::new();
        let mut personal_reference = personal_reference;
        if let Some((face, Some(person))) = personal_reference {
            active(person)?;
            let already_confirmed = tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM face_anchors n WHERE n.id=?1 AND n.person_id=?2 AND {REFERENCE})"),
                params![face,person], |r| r.get::<_,bool>(0))?;
            if already_confirmed {
                personal_reference = None;
            } else {
                previous_photos = Self::profile_photo_ids(&tx, person)?;
            }
        }
        let mut exclusions = None;
        let change = match change {
            Change::ApplyProfileSuggestion {profile_id, person_id, face_ids, rejected_face_ids} => {
                active(profile_id)?;
                active(person_id)?;
                if face_ids.is_empty() && rejected_face_ids.is_empty() {
                    return Err("Выберите лица или отметьте исключения.".into());
                }
                let eligibility = batch_eligible_photo();
                let mut eligible = tx.prepare(&eligibility)?;
                let mut unique = HashSet::new();
                for &face in &rejected_face_ids {
                    if !unique.insert(face)
                        || (person_id == profile_id && face_ids.contains(&face))
                        || eligible.query_row(params![face,profile_id], |r| r.get::<_,i64>(0)).optional()?.is_none()
                    {
                        return Err("Разметка или доступность лица изменилась. Исключения и назначения не сохранены.".into());
                    }
                }
                exclusions = Some((profile_id, rejected_face_ids));
                Change::BatchAssign {face_ids, person_id: Some(person_id), name: None, direct_face_id: None}
            }
            change => change,
        };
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
            Change::BatchAssign { face_ids, .. } if exclusions.is_some() && face_ids.is_empty() => {}
            Change::BatchAssign {
                face_ids,
                person_id,
                name: new_name,
                direct_face_id,
            } => {
                if face_ids.is_empty() || direct_face_id.is_some_and(|id| !face_ids.contains(&id)) {
                    return Err("Выберите лица для назначения.".into());
                }
                let (target, created_name) = match (person_id, new_name) {
                    (Some(id), None) => {
                        active(id)?;
                        (id, None)
                    }
                    (None, Some(s)) => {
                        let n = name(s)?;
                        tx.execute(
                            "INSERT INTO people(name,name_key) VALUES(?1,?2)",
                            params![n, n.to_lowercase()],
                        )?;
                        (tx.last_insert_rowid(), Some(n))
                    }
                    _ => return Err("Укажите человека или имя.".into()),
                };
                let mut photos = HashSet::new();
                {
                    let mut eligible = tx.prepare(&batch_eligible_photo())?;
                    for &face in &face_ids {
                        let photo: Option<i64> = eligible
                            .query_row(params![face, target], |r| r.get(0))
                            .optional()?;
                        let Some(photo) = photo else {
                            return Err("Одно из лиц уже размечено, отложено, отклонено или недоступно. Назначение не выполнено.".into());
                        };
                        if !photos.insert(photo) {
                            return Err("Выберите только одно лицо на каждом снимке.".into());
                        }
                    }
                }
                tx.execute("INSERT INTO people_batches(person_id,created_name,face_count) VALUES(?1,?2,?3)",
                    params![target, created_name, i64::try_from(face_ids.len())?])?;
                let batch_id = tx.last_insert_rowid();
                for &face in &face_ids {
                    let direct = Some(face) == direct_face_id;
                    if direct {
                        assign(&tx, face, target)?;
                    } else {
                        tx.execute(
                            "UPDATE face_anchors SET person_id=?2 WHERE id=?1",
                            params![face, target],
                        )?;
                    }
                    tx.execute(
                        "INSERT INTO people_batch_faces VALUES(?1,?2,?3)",
                        params![face, batch_id, direct],
                    )?;
                }
                tx.execute(
                    "UPDATE people SET portrait_face=?2 WHERE id=?1 AND portrait_face IS NULL",
                    params![target, face_ids[0]],
                )?;
                result = Some(batch_id);
            }
            Change::UndoBatch { batch_id } => {
                let Some((person, created_name)) = tx.query_row(
                    "SELECT person_id,created_name FROM people_batches b WHERE id=?1 AND undone=0
                     AND face_count=(SELECT COUNT(*) FROM people_batch_faces WHERE batch_id=b.id)",
                    [batch_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
                ).optional()? else {
                    return Err("После назначения разметка изменилась. Пакет больше нельзя отменить целиком.".into());
                };
                active(person)?;
                let mut stmt =
                    tx.prepare("SELECT face_id,direct FROM people_batch_faces WHERE batch_id=?1")?;
                let members = stmt
                    .query_map([batch_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(stmt);
                for (face, direct) in members {
                    if direct {
                        tx.execute("DELETE FROM face_decisions WHERE face_id=?1 AND person_id=?2 AND decision='confirmed'",
                            params![face,person])?;
                    }
                    tx.execute("UPDATE face_anchors SET person_id=NULL WHERE id=?1", [face])?;
                }
                tx.execute("UPDATE people_batches SET undone=1 WHERE id=?1", [batch_id])?;
                if let Some(created_name) = created_name {
                    let has_pins: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='quick_pins')",
                        [],
                        |r| r.get(0),
                    )?;
                    let pinned = has_pins
                        && tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM quick_pins WHERE object_id=?1)",
                            [person],
                            |r| r.get(0),
                        )?;
                    if !pinned {
                        tx.execute(
                            "DELETE FROM people WHERE id=?1 AND name=?2
                            AND NOT EXISTS(SELECT 1 FROM face_anchors WHERE person_id=?1)
                            AND NOT EXISTS(SELECT 1 FROM face_decisions WHERE person_id=?1)
                            AND NOT EXISTS(SELECT 1 FROM people WHERE merged_into=?1)",
                            params![person, created_name],
                        )?;
                    }
                }
            }
            Change::RejectHint { face_id, person_id } => {
                active(person_id)?;
                live(face_id)?;
                let changed = tx.execute(
                    "INSERT INTO face_decisions SELECT id,?2,'rejected'
                    FROM face_anchors WHERE id=?1 AND person_id IS NULL AND not_face=0
                    ON CONFLICT(face_id,person_id) DO NOTHING",
                    params![face_id, person_id],
                )?;
                if changed == 0 {
                    return Err("Разметка лица изменилась. Откройте его заново.".into());
                }
            }
            Change::ClearRejection { face_id, person_id } => {
                active(person_id)?;
                if tx.execute("DELETE FROM face_decisions WHERE face_id=?1 AND person_id=?2 AND decision='rejected'", params![face_id,person_id])? == 0 {
                    return Err("Отказ уже изменён. Обновите список отказов.".into());
                }
            }
            Change::ConfirmAssigned { face_id, person_id } => {
                active(person_id)?;
                live(face_id)?;
                let owner: Option<i64> = tx.query_row(
                    "SELECT person_id FROM face_anchors WHERE id=?1",
                    [face_id],
                    |r| r.get(0),
                )?;
                if owner != Some(person_id) {
                    return Err("Разметка лица изменилась. Откройте его заново.".into());
                }
                assign(&tx, face_id, person_id)?;
            }
            Change::NameFace {
                face_id,
                person_id,
                name: new_name,
            } => {
                live(face_id)?;
                let free: bool = tx.query_row(
                    "SELECT person_id IS NULL AND not_face=0 FROM face_anchors WHERE id=?1",
                    [face_id],
                    |r| r.get(0),
                )?;
                if !free {
                    return Err("Разметка лица изменилась. Откройте его заново.".into());
                }
                let person = match (person_id, new_name) {
                    (Some(id), None) => {
                        active(id)?;
                        id
                    }
                    (None, Some(s)) => {
                        let n = name(s)?;
                        tx.execute(
                            "INSERT INTO people(name,name_key) VALUES(?1,?2)",
                            params![n, n.to_lowercase()],
                        )?;
                        tx.last_insert_rowid()
                    }
                    _ => return Err("Укажите человека или имя.".into()),
                };
                assign(&tx, face_id, person)?;
                result = Some(person);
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
                // Only an individually confirmed source can override a target decision.
                tx.execute("INSERT INTO mosaic_rejections SELECT m.face_id,?2 FROM mosaic_rejections m
                    WHERE m.person_id=?1 AND NOT EXISTS(SELECT 1 FROM face_decisions d WHERE d.face_id=m.face_id AND d.person_id=?2)", params![source,target])?;
                tx.execute("INSERT INTO face_decisions SELECT face_id,?2,decision FROM face_decisions WHERE person_id=?1 ON CONFLICT(face_id,person_id) DO NOTHING",params![source,target])?;
                tx.execute("UPDATE face_decisions SET decision='confirmed' WHERE person_id=?2 AND face_id IN(
                    SELECT n.id FROM face_anchors n JOIN face_decisions d ON d.face_id=n.id
                    WHERE n.person_id=?2 AND d.person_id=?1 AND d.decision='confirmed')",params![source,target])?;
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
                tx.execute("INSERT INTO mosaic_rejections SELECT ?2,m.person_id FROM mosaic_rejections m
                    WHERE m.face_id=?1 AND NOT EXISTS(SELECT 1 FROM face_decisions d WHERE d.face_id=?2 AND d.person_id=m.person_id)", params![old_face,new_face])?;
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
            Change::ApplyProfileSuggestion { .. } => unreachable!(),
        }
        if let Some((profile, faces)) = exclusions {
            for face in faces {
                tx.execute("INSERT INTO face_decisions VALUES(?1,?2,'rejected')", params![face,profile])?;
                tx.execute("INSERT INTO mosaic_rejections VALUES(?1,?2)", params![face,profile])?;
            }
        }
        // A removed or moved portrait must never keep illustrating the wrong person.
        tx.execute("UPDATE people SET portrait_face=NULL,portrait_crop=NULL,portrait_file=NULL WHERE portrait_face IS NOT NULL AND NOT EXISTS(SELECT 1 FROM face_anchors n WHERE n.id=people.portrait_face AND n.person_id=people.id)",[])?;
        tx.execute(
            "INSERT INTO people_history(action,payload) VALUES('manual',?1)",
            [history],
        )?;
        let revision = tx.last_insert_rowid();
        let updated = if let Some((face, target)) = personal_reference {
            let owner = target.or(tx.query_row("SELECT person_id FROM face_anchors WHERE id=?1", [face], |r| r.get(0))?);
            if let Some(person_id) = owner {
                let photos = Self::profile_photo_ids(&tx, person_id)?;
                Some(SuggestionRefresh {
                    person_id,
                    revision,
                    new_photo_count: photos.difference(&previous_photos).count(),
                })
            } else { None }
        } else { None };
        tx.commit()?;
        Ok((result, updated))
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
        Self::collect_suggestions(&tx, person, after, include_weak, false, None)
    }

    pub fn suggestion_mosaic(&self, person: i64) -> Result<Suggestions> {
        let tx = self.db.unchecked_transaction()?;
        Self::collect_suggestions(&tx, person, 0, false, true, None)
    }

    pub fn profile_suggestion(&self, person: i64) -> Result<ProfileSuggestion> {
        let tx = self.db.unchecked_transaction()?;
        Self::collect_profile_suggestion(&tx, person)
    }

    fn profile_photo_ids(db: &Connection, person: i64) -> Result<HashSet<i64>> {
        Ok(Self::collect_profile_suggestion(db, person)?.items.into_iter().map(|face| face.photo_id).collect())
    }

    fn collect_profile_suggestion(db: &Connection, person: i64) -> Result<ProfileSuggestion> {
        active_person(db, person)?;
        let has_reference = db.query_row(&format!("SELECT EXISTS(
            SELECT 1 FROM face_anchors n JOIN catalog.photos p ON p.path=n.path
            JOIN face_bindings b ON b.anchor_id=n.id
            JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal
            WHERE n.person_id=?1 AND n.not_face=0 AND {LIVE} AND {AVAILABLE}
              AND {REFERENCE} AND v.embedding IS NOT NULL)"), [person], |r| r.get::<_,bool>(0))?;
        if !has_reference {
            return Ok(ProfileSuggestion { items: Vec::new(), preselected_face_ids: Vec::new(), source_count: 0 });
        }
        let mut rejected = db.prepare("SELECT face_id FROM mosaic_rejections WHERE person_id=?1")?;
        let rejected: HashSet<_> = rejected.query_map([person], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<_>>()?;
        // Keep base grouping intact. A saved mosaic refusal removes only its own
        // frame from the target profile's vote and from the per-photo choices.
        let groups: Vec<Vec<_>> = Self::collect_clusters(db, DEFAULT_GROUP_THRESHOLD)?
            .into_iter()
            .filter_map(|group| {
                profile_group_members(&group.members, person, |id| rejected.contains(&id))
                    .map(|members| members.iter().map(|member| member.face_id).collect())
            })
            .collect();
        let mut card = ProfileSuggestion {
            items: Vec::new(),
            preselected_face_ids: Vec::new(),
            source_count: groups.len(),
        };
        if groups.is_empty() {
            return Ok(card);
        }

        let face_ids: HashSet<_> = groups.iter().flatten().copied().collect();
        let mosaic = Self::collect_suggestions(db, person, 0, false, true, Some(&face_ids))?;
        let mosaic_ids: HashSet<_> = mosaic.items.iter().map(|face| face.id).collect();
        card.items = mosaic.items;
        // Faces that fail the mosaic filter stay available for manual review.
        // Keep the mosaic's ranking for the eligible faces.
        for id in groups.into_iter().flatten() {
            if !mosaic_ids.contains(&id) {
                card.items.push(Self::read_face(db, id)?);
            }
        }
        let mut per_photo = HashMap::<_, usize>::new();
        for face in &card.items {
            *per_photo.entry(face.photo_id).or_default() += 1;
        }
        card.preselected_face_ids = card.items.iter()
            .filter(|face| per_photo[&face.photo_id] == 1
                && face.score.is_some_and(|score| score >= STRICT_SUGGESTION_MINIMUM))
            .map(|face| face.id)
            .collect();
        Ok(card)
    }

    pub fn assignable_faces(&self, person: i64, faces: &[i64]) -> Result<Vec<i64>> {
        let tx = self.db.unchecked_transaction()?;
        active_person(&tx, person)?;
        let mut eligible = tx.prepare(&batch_eligible_photo())?;
        let mut result = Vec::new();
        for &face in faces {
            if eligible
                .query_row(params![face, person], |r| r.get::<_, i64>(0))
                .optional()?
                .is_some()
            {
                result.push(face);
            }
        }
        Ok(result)
    }

    fn collect_suggestions(
        tx: &Connection,
        person: i64,
        after: i64,
        include_weak: bool,
        mosaic: bool,
        members: Option<&HashSet<i64>>,
    ) -> Result<Suggestions> {
        let reference_join = format!("FROM face_anchors n JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path WHERE n.person_id=?1 AND n.not_face=0 AND {LIVE} AND {AVAILABLE} AND {REFERENCE} AND v.embedding IS NOT NULL");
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
        let mut negatives=tx.prepare(&format!("SELECT v.embedding FROM face_decisions d JOIN face_anchors n ON n.id=d.face_id JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path WHERE d.person_id=?1 AND d.decision='rejected' AND NOT {EXACT_REJECTION} AND {LIVE} AND {AVAILABLE} AND a.pipeline_key=?2 AND v.embedding IS NOT NULL ORDER BY n.id DESC LIMIT 64"))?;
        let negatives = negatives
            .query_map(params![person, pipeline], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        output.negative_count = negatives.len() as u32;
        let assigned_filter = if mosaic {
            format!("AND NOT EXISTS({})", same_photo_assignment("?1"))
        } else {
            String::new()
        };
        let eligible_face = batch_unknown_face("?1");
        let mut stmt=tx.prepare(&format!("SELECT n.id,p.id,n.path,n.content_revision,n.width,n.height,({LIVE}),n.geometry,n.person_id,NULL,n.not_face,NULL,v.embedding,0
            FROM face_anchors n JOIN catalog.photos p ON p.path=n.path
            JOIN face_bindings b ON b.anchor_id=n.id JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal
            JOIN face_analyses a ON a.path=v.path
            WHERE n.id>?2 AND {eligible_face} AND a.pipeline_key=?3 AND v.embedding IS NOT NULL
            {assigned_filter}
            AND NOT EXISTS(SELECT 1 FROM face_anchors old JOIN face_decisions d ON d.face_id=old.id
                WHERE old.path=n.path AND old.reconciled_to IS NULL AND old.current=0 AND d.person_id=?1 AND NOT {EXACT_REJECTION})
            ORDER BY n.id LIMIT ?4"))?;
        let scan_limit = if mosaic { -1 } else { 1024 };
        let rank = |a: &(bool, f32, FaceItem), b: &(bool, f32, FaceItem)| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.2.id.cmp(&b.2.id))
        };
        let mut ranked = Vec::new();
        let mut last = after;
        for row in stmt.query_map(params![person, after, pipeline, scan_limit], |r| {
            Ok((face_row(r)?, r.get::<_, Vec<u8>>(12)?))
        })? {
            let (mut face, bytes) = row?;
            last = face.id;
            output.examined += 1;
            if members.is_some_and(|ids| !ids.contains(&face.id)) {
                continue;
            }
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
                if !mosaic {
                    ranked.sort_by(rank);
                    ranked.truncate(12);
                }
            }
        }
        if mosaic {
            ranked.sort_by(rank);
        }
        output.next = if !mosaic && output.examined == 1024 {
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
        tx.execute("DELETE FROM people_batch_faces WHERE face_id=?1", [face])?;
        tx.execute(
            "INSERT INTO people_history(action,payload) VALUES('portrait',?1)",
            [format!("{person}:{face}:{crop:?}")],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn latest_batch(&self) -> Result<Option<PeopleBatch>> {
        Ok(self
            .db
            .query_row(
                "SELECT id,face_count FROM people_batches b WHERE undone=0
             AND face_count=(SELECT COUNT(*) FROM people_batch_faces WHERE batch_id=b.id)
             ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok(PeopleBatch {
                        id: r.get(0)?,
                        photo_count: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn photo_match(&self, face_id: i64) -> Result<PhotoMatch> {
        let tx = self.db.unchecked_transaction()?;
        let mut output = PhotoMatch {
            candidate: None,
            extras: vec![],
        };
        let mut face_query = tx.prepare(&unknown_vectors("AND n.id=?1"))?;
        let Some(face) = face_query
            .query_row([face_id], match_row)
            .optional()?
            .and_then(MatchFace::decode)
        else {
            return Ok(output);
        };
        let matcher = MatchProfiles::load(&tx)?;
        output.candidate = matcher.candidate(&face).cloned();
        let Some(candidate) = &output.candidate else {
            return Ok(output);
        };

        let mut stmt = tx.prepare(&unknown_vectors("AND p.id<>?1 AND a.pipeline_key=?2"))?;
        let mut photos = HashMap::new();
        for row in stmt.query_map(params![face.member.photo_id, face.pipeline], match_row)? {
            let Some(mut other) = MatchFace::decode(row?) else {
                continue;
            };
            let score = dot(&face.vector, &other.vector);
            if score >= 0.65
                && matcher
                    .candidate(&other)
                    .is_some_and(|p| p.id == candidate.id)
            {
                other.member.candidate_id = Some(candidate.id);
                photos
                    .entry(other.member.photo_id)
                    .and_modify(|previous| *previous = None)
                    .or_insert(Some((score, other.member)));
            }
        }
        let mut extras: Vec<_> = photos.into_values().flatten().collect();
        extras.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.face_id.cmp(&b.1.face_id))
        });
        output.extras = extras
            .into_iter()
            .map(|(_, member)| member)
            .take(24)
            .collect();
        Ok(output)
    }

    pub fn clusters(&self, threshold: f32) -> Result<Vec<FaceCluster>> {
        let tx = self.db.unchecked_transaction()?;
        Self::collect_clusters(&tx, threshold)
    }

    pub fn cluster_overview(&self) -> Result<ClusterOverview> {
        let tx = self.db.unchecked_transaction()?;
        let clusters = Self::collect_clusters(&tx, DEFAULT_GROUP_THRESHOLD)?;
        let mut stmt = tx.prepare("SELECT face_id,person_id FROM mosaic_rejections")?;
        let rejected: HashSet<(i64, i64)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut profiles = std::collections::BTreeMap::<i64, (ProfileGroup, HashSet<i64>)>::new();
        let mut groups = Vec::new();
        for mut group in clusters {
            let candidates: HashSet<_> = group.members.iter().filter_map(|m| m.candidate_id).collect();
            let mut covered = HashSet::new();
            for person_id in candidates {
                let Some(members) = profile_group_members(&group.members, person_id, |id| {
                    rejected.contains(&(id, person_id))
                }) else {
                    continue;
                };
                let (profile, photos) = match profiles.entry(person_id) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let name = tx.query_row("SELECT name FROM people WHERE id=?1", [person_id], |r| r.get(0))?;
                        entry.insert((ProfileGroup {
                            person: NamedMatch { id: person_id, name },
                            representative_face_id: members[0].face_id,
                            face_count: 0,
                            photo_count: 0,
                        }, HashSet::new()))
                    }
                };
                for member in members {
                    covered.insert(member.face_id);
                    photos.insert(member.photo_id);
                    profile.face_count += 1;
                }
                profile.photo_count = photos.len();
            }
            if covered.len() == group.members.len() {
                continue;
            }
            if !covered.is_empty() {
                // Refused frames stay in the manual queue even when the remaining
                // frames from their group are visible in a profile suggestion.
                group.members.retain(|member| !covered.contains(&member.face_id));
                let first = &group.members[0];
                group.representative_face_id = first.face_id;
                group.representative_photo_id = first.photo_id;
                group.representative_path = first.path.clone();
                group.face_ids = group.members.iter().map(|member| member.face_id).collect();
                let mut seen = HashSet::new();
                group.photo_ids = group.members.iter().map(|member| member.photo_id)
                    .filter(|id| seen.insert(*id)).collect();
                group.count = group.members.len();
                group.candidate = None;
            }
            groups.push(group);
        }
        let mut profiles: Vec<_> = profiles.into_values().map(|(profile, _)| profile).collect();
        profiles.sort_by_key(|profile| std::cmp::Reverse(profile.face_count));
        Ok(ClusterOverview { profiles, groups })
    }

    fn collect_clusters(tx: &Connection, threshold: f32) -> Result<Vec<FaceCluster>> {
        let threshold = threshold.clamp(0.4, 0.95);
        let matcher = MatchProfiles::load(tx)?;
        let mut stmt = tx.prepare(&unknown_vectors(""))?;

        struct Draft {
            centroid: [f64; 128],
            pipeline: String,
            members: Vec<ReviewMember>,
            photo_ids: Vec<i64>,
            total_sim: f32,
        }

        let mut drafts: Vec<Draft> = Vec::new();
        for row in stmt.query_map([], match_row)? {
            let Some(mut face) = MatchFace::decode(row?) else {
                continue;
            };
            face.member.candidate_id = matcher.candidate(&face).map(|p| p.id);
            let vec = face.vector;
            let photo_id = face.member.photo_id;

            let mut best_idx = None;
            let mut best_sim = -1.0f32;

            for (idx, draft) in drafts
                .iter()
                .enumerate()
                .filter(|(_, draft)| draft.pipeline == face.pipeline)
            {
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
                draft.members.push(face.member);
                if !draft.photo_ids.contains(&photo_id) {
                    draft.photo_ids.push(photo_id);
                }
                draft.total_sim += best_sim;
                let count = draft.members.len() as f64;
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
                    pipeline: face.pipeline,
                    members: vec![face.member],
                    photo_ids: vec![photo_id],
                    total_sim: 1.0,
                });
            }
        }

        // Sort clusters: larger clusters first
        drafts.sort_by_key(|a| std::cmp::Reverse(a.members.len()));

        let clusters = drafts
            .into_iter()
            .enumerate()
            .map(|(id, draft)| {
                let count = draft.members.len();
                let avg_score = if count > 1 {
                    draft.total_sim / (count as f32)
                } else {
                    1.0
                };
                let recognized: HashSet<_> = draft
                    .members
                    .iter()
                    .filter_map(|m| m.candidate_id)
                    .collect();
                let duplicate_photo = count > draft.photo_ids.len();
                let mixed = recognized.len() > 1 || duplicate_photo;
                let candidate = (!mixed
                    && recognized.len() == 1
                    && draft
                        .members
                        .iter()
                        .filter(|m| m.candidate_id.is_some())
                        .count()
                        * 2
                        > count)
                    .then(|| {
                        recognized
                            .iter()
                            .next()
                            .and_then(|id| matcher.names.get(id))
                            .cloned()
                    })
                    .flatten();
                let representative = &draft.members[0];
                FaceCluster {
                    id: id + 1,
                    representative_face_id: representative.face_id,
                    representative_photo_id: representative.photo_id,
                    representative_path: representative.path.clone(),
                    face_ids: draft.members.iter().map(|m| m.face_id).collect(),
                    photo_ids: draft.photo_ids,
                    count,
                    avg_score,
                    members: draft.members,
                    candidate,
                    mixed,
                }
            })
            .collect();

        Ok(clusters)
    }
}

fn profile_group_members(
    members: &[ReviewMember],
    person: i64,
    is_rejected: impl Fn(i64) -> bool,
) -> Option<Vec<&ReviewMember>> {
    let mut photos = HashSet::new();
    let mut eligible = Vec::new();
    for member in members.iter().filter(|member| !is_rejected(member.face_id)) {
        if member.candidate_id != Some(person) || !photos.insert(member.photo_id) {
            return None;
        }
        eligible.push(member);
    }
    (!eligible.is_empty()).then_some(eligible)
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
#[derive(Debug, Serialize)]
pub struct ProfileSuggestion {
    pub items: Vec<FaceItem>,
    pub preselected_face_ids: Vec<i64>,
    pub source_count: usize,
}

pub const DEFAULT_GROUP_THRESHOLD: f32 = 0.65;
const STRICT_SUGGESTION_MINIMUM: f32 = 0.60;
// OpenCV's published SFace LFW operating point. A provisional review filter,
// NOT a calibrated probability, archive-wide guarantee, or auto-assignment rule.
const SFACE_REVIEW_FLOOR: f32 = 0.363;
const NAMED_MATCH_MINIMUM: f32 = 0.54;
const NAMED_MATCH_MARGIN: f32 = 0.06;

fn active_person(db: &Connection, person: i64) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM people WHERE id=?1 AND merged_into IS NULL)",
        [person],
        |r| r.get::<_, bool>(0),
    )? {
        return Err("Человек больше недоступен. Обновите список.".into());
    }
    Ok(())
}

fn batch_unknown_face(person: &str) -> String {
    format!("n.person_id IS NULL AND n.not_face=0 AND {LIVE} AND {AVAILABLE}
        AND NOT EXISTS(SELECT 1 FROM face_decisions d WHERE d.face_id=n.id AND d.person_id={person})")
}

fn same_photo_assignment(person: &str) -> String {
    format!("SELECT 1 FROM face_anchors other WHERE other.path=n.path
        AND other.person_id={person} AND other.current=1 AND other.content_revision=p.content_revision
        AND other.size_bytes=p.size_bytes AND other.modified_ns=p.modified_ns")
}

fn batch_eligible_photo() -> String {
    let unknown = batch_unknown_face("?2");
    let assigned = same_photo_assignment("?2");
    format!("SELECT p.id FROM face_anchors n JOIN catalog.photos p ON p.path=n.path
        WHERE n.id=?1 AND {unknown} AND NOT EXISTS({assigned})")
}

fn unknown_vectors(filter: &str) -> String {
    format!("SELECT n.id,p.id,n.path,a.pipeline_key,v.embedding
        FROM face_anchors n JOIN catalog.photos p ON p.path=n.path
        JOIN face_bindings b ON b.anchor_id=n.id
        JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal
        JOIN face_analyses a ON a.path=v.path
        WHERE n.person_id IS NULL AND n.not_face=0 AND {LIVE} AND {AVAILABLE} AND v.embedding IS NOT NULL
        {filter} ORDER BY n.id")
}

fn match_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(ReviewMember, String, Vec<u8>)> {
    Ok((
        ReviewMember {
            face_id: row.get(0)?,
            photo_id: row.get(1)?,
            path: row.get(2)?,
            candidate_id: None,
        },
        row.get(3)?,
        row.get(4)?,
    ))
}

struct MatchFace {
    member: ReviewMember,
    pipeline: String,
    vector: [f32; 128],
}

impl MatchFace {
    fn decode((member, pipeline, blob): (ReviewMember, String, Vec<u8>)) -> Option<Self> {
        Some(Self {
            member,
            pipeline,
            vector: decode_vector(&blob)?,
        })
    }
}

#[derive(Default)]
struct MatchProfiles {
    names: HashMap<i64, NamedMatch>,
    centers: HashMap<String, Vec<(i64, [f32; 128])>>,
    negatives: HashMap<(String, i64), Vec<[f32; 128]>>,
    blocked_faces: HashSet<(i64, i64)>,
    blocked_photos: HashSet<(i64, i64)>,
}

impl MatchProfiles {
    fn load(db: &Connection) -> Result<Self> {
        let mut profiles = Self::default();
        let mut stmt = db.prepare(&format!("SELECT h.id,h.name,a.pipeline_key,v.embedding
            FROM face_anchors n JOIN people h ON h.id=n.person_id AND h.merged_into IS NULL
            JOIN catalog.photos p ON p.path=n.path JOIN face_bindings b ON b.anchor_id=n.id
            JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal JOIN face_analyses a ON a.path=v.path
            WHERE n.not_face=0 AND {LIVE} AND {AVAILABLE} AND {REFERENCE} AND v.embedding IS NOT NULL
            ORDER BY n.id"))?;
        let mut sums = HashMap::<_, [f64; 128]>::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
            ))
        })?;
        for row in rows {
            let (id, name, pipeline, blob) = row?;
            let Some(vector) = decode_vector(&blob) else {
                continue;
            };
            profiles.names.entry(id).or_insert(NamedMatch { id, name });
            let sum = sums.entry((pipeline, id)).or_insert([0.; 128]);
            for (s, v) in sum.iter_mut().zip(vector) {
                *s += f64::from(v);
            }
        }
        for ((pipeline, id), sum) in sums {
            let norm = sum.iter().map(|x| x * x).sum::<f64>().sqrt();
            if norm > f64::EPSILON {
                profiles
                    .centers
                    .entry(pipeline)
                    .or_default()
                    .push((id, sum.map(|s| (s / norm) as f32)));
            }
        }
        if profiles.centers.is_empty() {
            return Ok(profiles);
        }
        let mut stmt = db.prepare(&format!(
            "SELECT p.id,n.person_id FROM face_anchors n
            JOIN catalog.photos p ON p.path=n.path WHERE n.person_id IS NOT NULL AND ({LIVE})
            UNION SELECT p.id,d.person_id FROM face_anchors n JOIN catalog.photos p ON p.path=n.path
            JOIN face_decisions d ON d.face_id=n.id WHERE n.reconciled_to IS NULL AND NOT({LIVE}) AND NOT {EXACT_REJECTION}"
        ))?;
        for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            profiles.blocked_photos.insert(row?);
        }
        let mut stmt = db.prepare(&format!("SELECT d.face_id,d.person_id,d.decision,a.pipeline_key,v.embedding,{EXACT_REJECTION}
            FROM face_decisions d JOIN face_anchors n ON n.id=d.face_id JOIN catalog.photos p ON p.path=n.path
            LEFT JOIN face_bindings b ON b.anchor_id=n.id LEFT JOIN face_vectors v ON v.path=b.path AND v.ordinal=b.ordinal
            LEFT JOIN face_analyses a ON a.path=v.path WHERE ({LIVE}) AND d.decision!='confirmed' ORDER BY n.id DESC"))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<Vec<u8>>>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        for row in rows {
            let (face, id, decision, pipeline, blob, exact) = row?;
            profiles.blocked_faces.insert((face, id));
            if let (Some(pipeline), Some(vector)) =
                (pipeline, blob.as_deref().and_then(decode_vector))
            {
                if decision == "rejected" && !exact && profiles.names.contains_key(&id) {
                    let negatives = profiles.negatives.entry((pipeline, id)).or_default();
                    if negatives.len() < 64 {
                        negatives.push(vector);
                    }
                }
            }
        }
        Ok(profiles)
    }

    fn candidate(&self, face: &MatchFace) -> Option<&NamedMatch> {
        let mut best = (-1., 0);
        let mut second: f32 = -1.;
        for (person, center) in self.centers.get(&face.pipeline)? {
            let score = dot(center, &face.vector);
            if score > best.0 {
                second = best.0;
                best = (score, *person);
            } else {
                second = second.max(score);
            }
        }
        let (score, id) = best;
        if score < NAMED_MATCH_MINIMUM
            || score - second < NAMED_MATCH_MARGIN
            || self.blocked_faces.contains(&(face.member.face_id, id))
            || self.blocked_photos.contains(&(face.member.photo_id, id))
        {
            return None;
        }
        if self
            .negatives
            .get(&(face.pipeline.clone(), id))
            .is_some_and(|vectors| vectors.iter().any(|v| dot(v, &face.vector) >= score))
        {
            return None;
        }
        self.names.get(&id)
    }
}

fn dot(a: &[f32; 128], b: &[f32; 128]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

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
    let key = format!(
        "{id}:{}:{}:{:?}:{crop:?}",
        face.path, face.content_revision, face.bounds
    );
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
