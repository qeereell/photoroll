//! Versioned saved queries. No photo membership is stored or copied.
use crate::{catalog::GalleryQuery, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, time::Duration};

const PREFIX: &str = "smart-folder.v1.";
const MAX_FOLDERS: u32 = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub id: i64,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub search: String,
    pub favorite_only: bool,
    pub root: Option<Reference>, // label is the exact path, also guards reused root IDs
    pub people: Vec<Reference>,
    pub people_epoch: Option<String>,
    pub year: Option<u32>,
    pub month: Option<u32>,
    pub place: Option<Reference>, // GeoNames ID, stable across metadata refreshes
    pub camera: Option<String>,   // exact normalized EXIF make/model key
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub version: u32,
    pub id: String,
    pub revision: u32,
    pub name: String,
    pub rules: Rules,
}

#[derive(Debug, Serialize)]
pub struct Resolved {
    #[serde(flatten)]
    pub folder: Folder,
    pub issues: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        name: String,
        rules: Rules,
    },
    Update {
        id: String,
        revision: u32,
        rules: Rules,
    },
    Rename {
        id: String,
        revision: u32,
        name: String,
    },
    Delete {
        id: String,
        revision: u32,
    },
}

fn open(database: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(3))?;
    Ok(db)
}

fn key(id: &str) -> Result<String> {
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Некорректный идентификатор Smart-папки".into());
    }
    Ok(format!("{PREFIX}{id}"))
}

fn validate(r: &mut Rules) -> Result<()> {
    r.search = r.search.trim().to_owned();
    r.people.sort_by_key(|p| p.id);
    if r.people.len() > 32
        || r.people.windows(2).any(|w| w[0].id == w[1].id)
        || r.people
            .iter()
            .chain(r.root.iter())
            .chain(r.place.iter())
            .any(|p| p.id <= 0 || p.label.len() > 4096)
        || r.search.len() > 4096
        || r.camera
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 1024)
        || r.year.is_some_and(|y| !(1..=9999).contains(&y))
        || r.month.is_some_and(|m| !(1..=12).contains(&m))
        || (r.month.is_some() && r.year.is_none())
    {
        return Err("Некорректные условия Smart-папки".into());
    }
    if r.search.is_empty()
        && !r.favorite_only
        && r.root.is_none()
        && r.people.is_empty()
        && r.year.is_none()
        && r.place.is_none()
        && r.camera.is_none()
    {
        return Err("Сначала выберите хотя бы одно условие для Smart-папки".into());
    }
    Ok(())
}

fn name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 120 || value.chars().any(char::is_control) {
        return Err("Введите название от 1 до 120 символов без переноса строки".into());
    }
    Ok(value.to_owned())
}

// Stored in the identities DB itself: deleting/recreating faces.sqlite cannot
// silently rebind a saved numeric ID to an unrelated person. Full catalog reset
// removes the settings (and all folders) through the existing reset lifecycle.
fn epoch(database: &Path, create: bool) -> Result<String> {
    let path = database.with_file_name("faces.sqlite");
    let db = Connection::open_with_flags(
        path,
        if create {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        },
    )?;
    db.busy_timeout(Duration::from_secs(3))?;
    if create {
        db.execute_batch("CREATE TABLE IF NOT EXISTS smart_folder_identity_epoch(id INTEGER PRIMARY KEY CHECK(id=1),token TEXT NOT NULL); INSERT OR IGNORE INTO smart_folder_identity_epoch VALUES(1,lower(hex(randomblob(16))));")?;
    }
    Ok(db.query_row(
        "SELECT token FROM smart_folder_identity_epoch WHERE id=1",
        [],
        |r| r.get(0),
    )?)
}

struct Resolver {
    faces: Option<Connection>,
    epoch: Option<String>,
    labels: HashMap<i64, Option<String>>,
}
impl Resolver {
    fn new(database: &Path) -> Self {
        let faces = Connection::open_with_flags(
            database.with_file_name("faces.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok();
        let epoch = faces.as_ref().and_then(|db| {
            db.query_row(
                "SELECT token FROM smart_folder_identity_epoch WHERE id=1",
                [],
                |r| r.get(0),
            )
            .ok()
        });
        Self {
            faces,
            epoch,
            labels: HashMap::new(),
        }
    }
    fn issues(&mut self, db: &Connection, r: &mut Rules) -> Result<Vec<String>> {
        let mut issues = vec![];
        if let Some(root) = &r.root {
            let path: Option<String> = db
                .query_row("SELECT path FROM roots WHERE id=?1", [root.id], |row| {
                    row.get(0)
                })
                .optional()?;
            if path.as_deref() != Some(&root.label) {
                issues.push("Папка-источник больше не подключена. Выберите её заново.".into());
            }
        }
        if !r.people.is_empty() {
            if self.epoch.as_ref() != r.people_epoch.as_ref() || r.people_epoch.is_none() {
                issues.push("База людей была очищена или заменена. Выберите людей заново.".into());
            } else {
                let faces = self.faces.as_ref().ok_or("База людей недоступна")?;
                for person in &mut r.people {
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        self.labels.entry(person.id)
                    {
                        entry.insert(
                            faces
                                .query_row(
                                    "SELECT name FROM people WHERE id=?1 AND merged_into IS NULL",
                                    [person.id],
                                    |row| row.get(0),
                                )
                                .optional()?,
                        );
                    }
                    if let Some(label) = &self.labels[&person.id] {
                        person.label.clone_from(label);
                    } else {
                        issues.push(format!(
                            "Человек «{}» удалён или объединён. Выберите его заново.",
                            person.label
                        ));
                    }
                }
            }
        }
        Ok(issues)
    }
}
fn issues(db: &Connection, database: &Path, r: &mut Rules) -> Result<Vec<String>> {
    Resolver::new(database).issues(db, r)
}

pub fn list(database: &Path) -> Result<Vec<Resolved>> {
    let db = open(database)?;
    let mut stmt =
        db.prepare("SELECT value FROM settings WHERE key LIKE 'smart-folder.v1.%' ORDER BY key")?;
    let mut result = vec![];
    let mut resolver = Resolver::new(database);
    for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let mut folder: Folder =
            serde_json::from_str(&row?).map_err(|_| "Не удалось прочитать условия Smart-папки")?;
        if folder.version != 1 {
            return Err("Эта версия Smart-папки пока не поддерживается".into());
        }
        validate(&mut folder.rules)?;
        let issues = resolver.issues(&db, &mut folder.rules)?;
        result.push(Resolved { folder, issues });
    }
    result.sort_by(|a, b| {
        a.folder
            .name
            .to_lowercase()
            .cmp(&b.folder.name.to_lowercase())
            .then(a.folder.id.cmp(&b.folder.id))
    });
    Ok(result)
}

pub fn change(database: &Path, change: Change) -> Result<Option<Resolved>> {
    let mut db = open(database)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut folder = match &change {
        Change::Create { name: value, rules } => {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM settings WHERE key LIKE 'smart-folder.v1.%'",
                [],
                |r| r.get(0),
            )?;
            if count as u32 >= MAX_FOLDERS {
                return Err("Можно сохранить не более 200 Smart-папок".into());
            }
            Folder {
                version: 1,
                id: tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?,
                revision: 0,
                name: name(value)?,
                rules: rules.clone(),
            }
        }
        Change::Update { id, revision, .. }
        | Change::Rename { id, revision, .. }
        | Change::Delete { id, revision } => {
            let json: String = tx
                .query_row("SELECT value FROM settings WHERE key=?1", [key(id)?], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or("Smart-папка уже удалена. Обновите список.")?;
            let folder: Folder = serde_json::from_str(&json)?;
            if folder.version != 1 {
                return Err("Эта версия Smart-папки пока не поддерживается".into());
            }
            if folder.revision != *revision {
                return Err(
                    "Smart-папка уже изменена. Откройте её заново перед сохранением.".into(),
                );
            }
            folder
        }
    };
    let deleting = matches!(&change, Change::Delete { .. });
    match change {
        Change::Delete { .. } => {
            tx.execute("DELETE FROM settings WHERE key=?1", [key(&folder.id)?])?;
        }
        action => {
            if let Change::Rename { name: value, .. } = &action {
                folder.name = name(value)?;
            } else {
                if let Change::Update { rules, .. } = action {
                    folder.rules = rules;
                }
                validate(&mut folder.rules)?;
                if folder.rules.people.is_empty() {
                    folder.rules.people_epoch = None;
                } else if folder.rules.people_epoch.is_none() {
                    folder.rules.people_epoch = Some(epoch(database, true)?);
                }
                let problems = issues(&tx, database, &mut folder.rules)?;
                if !problems.is_empty() {
                    return Err(problems.join(" ").into());
                }
            }
            folder.revision = folder
                .revision
                .checked_add(1)
                .ok_or("Слишком много изменений Smart-папки")?;
            let json = serde_json::to_string(&folder)?;
            if json.len() > 16_384 {
                return Err("Условия Smart-папки слишком длинные".into());
            }
            tx.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key(&folder.id)?, json])?;
        }
    }
    let response_issues = if deleting {
        vec![]
    } else {
        issues(&tx, database, &mut folder.rules)?
    };
    tx.commit()?;
    if deleting {
        Ok(None)
    } else {
        // The committed object is returned directly. A later sidebar refresh
        // failure must never force a duplicate create or stale-revision retry.
        Ok(Some(Resolved {
            folder,
            issues: response_issues,
        }))
    }
}

/// Runs for saved-query gallery, day groups AND viewer neighbors. Edits use the
/// same guard until people are explicitly selected again. No silent widening.
pub(crate) fn guard(db: &Connection, _database: &Path, q: &GalleryQuery) -> Result<()> {
    if let Some(expected) = &q.people_epoch {
        let actual: Option<String> = db
            .query_row(
                "SELECT token FROM identities.smart_folder_identity_epoch WHERE id=1",
                [],
                |r| r.get(0),
            )
            .ok();
        if actual.as_ref() != Some(expected) {
            return Err(
                "База людей изменилась. Выберите людей заново в условиях Smart-папки.".into(),
            );
        }
        for id in &q.person_ids {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM identities.people WHERE id=?1 AND merged_into IS NULL)", [id], |r| r.get(0))?;
            if !exists {
                return Err(
                    "Один из людей удалён или объединён. Измените условия Smart-папки.".into(),
                );
            }
        }
    }
    if let Some(expected) = &q.root_path {
        let actual: Option<String> = db
            .query_row("SELECT path FROM roots WHERE id=?1", [q.root_id], |r| {
                r.get(0)
            })
            .optional()?;
        if actual.as_ref() != Some(expected) {
            return Err(
                "Папка-источник больше не подключена. Измените условия Smart-папки.".into(),
            );
        }
    }
    Ok(())
}
