//! Video catalog is deliberately separate from every photographic analysis pipeline.
use crate::{modified_key, Result, ScanReport};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|x| x.to_str()).is_some_and(|x| {
        matches!(
            x.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "m4v" | "mkv"
        )
    })
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS videos (
        id INTEGER PRIMARY KEY,path TEXT NOT NULL UNIQUE,size_bytes INTEGER NOT NULL,
        modified_ns TEXT NOT NULL,content_revision INTEGER NOT NULL DEFAULT 1,
        metadata_state TEXT NOT NULL DEFAULT 'pending',details TEXT,favorite INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS video_roots (
        root_id INTEGER NOT NULL REFERENCES roots(id),video_id INTEGER NOT NULL REFERENCES videos(id),
        seen_scan_id INTEGER NOT NULL REFERENCES scans(id),available INTEGER NOT NULL DEFAULT 1,
        PRIMARY KEY(root_id,video_id));
        CREATE INDEX IF NOT EXISTS video_available ON video_roots(video_id,available,root_id);")?;
    Ok(())
}

pub(crate) fn record(
    db: &Connection,
    root: i64,
    report: &mut ScanReport,
    path: &Path,
    metadata: &crate::source_stamp::SourceMetadata,
) -> Result<()> {
    let path = path.to_str().ok_or("Video path is not Unicode")?;
    let modified = metadata.modified_key();
    let size = i64::try_from(metadata.size)?;
    let old: Option<(i64, i64, String)> = db
        .query_row(
            "SELECT id,size_bytes,modified_ns FROM videos WHERE path=?1",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let id = if let Some((id, s, m)) = old {
        if size == s && modified == m {
            report.unchanged += 1;
        } else {
            db.execute("UPDATE videos SET size_bytes=?1,modified_ns=?2,content_revision=content_revision+1,metadata_state='pending',details=NULL WHERE id=?3",params![size,modified,id])?;
            report.changed += 1;
        }
        id
    } else {
        db.execute(
            "INSERT INTO videos(path,size_bytes,modified_ns) VALUES(?1,?2,?3)",
            params![path, size, modified],
        )?;
        report.added += 1;
        db.last_insert_rowid()
    };
    db.execute("INSERT INTO video_roots VALUES(?1,?2,?3,1) ON CONFLICT(root_id,video_id) DO UPDATE SET seen_scan_id=excluded.seen_scan_id,available=1",params![root,id,report.scan_id])?;
    report.candidate_bytes += metadata.size;
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub taken_at: Option<String>,
    pub camera: Option<String>,
    pub location: Option<String>,
    pub issue: Option<String>,
    pub poster_issue: Option<String>,
}
#[derive(Clone, Serialize)]
pub struct Video {
    pub id: i64,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_ns: String,
    pub content_revision: i64,
    pub favorite: bool,
    pub metadata_state: String,
    pub details: Option<Details>,
}
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Video> {
    let json: Option<String> = r.get(6)?;
    Ok(Video {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        size_bytes: r.get::<_, i64>(2)? as u64,
        modified_ns: r.get(3)?,
        content_revision: r.get(4)?,
        favorite: r.get(7)?,
        metadata_state: r.get(5)?,
        details: json.and_then(|s| serde_json::from_str(&s).ok()),
    })
}
fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(db)
}
const AVAILABLE: &str =
    "EXISTS(SELECT 1 FROM video_roots r WHERE r.video_id=v.id AND r.available=1)";
pub fn get(database: &Path, id: i64) -> Result<Video> {
    Ok(open(database)?.query_row(
        &format!("SELECT v.* FROM videos v WHERE id=?1 AND {AVAILABLE}"),
        [id],
        row,
    )?)
}
pub fn verify(video: &Video) -> Result<()> {
    let metadata = std::fs::metadata(&video.path)
        .map_err(|_| "Видеофайл недоступен. Подключите накопитель и обновите папку.")?;
    if metadata.len() != video.size_bytes || modified_key(&metadata)? != video.modified_ns {
        return Err("Видеофайл изменился. Обновите папку перед просмотром.".into());
    }
    Ok(())
}
pub fn save(database: &Path, video: &Video, details: &Details) -> Result<()> {
    verify(video)?;
    let changed = open(database)?.execute(
        "UPDATE videos SET details=?1,metadata_state=?2 WHERE id=?3 AND content_revision=?4",
        params![
            serde_json::to_string(details)?,
            if details.issue.is_some() {
                "unavailable"
            } else {
                "ready"
            },
            video.id,
            video.content_revision
        ],
    )?;
    if changed != 1 {
        return Err("Видео изменилось во время чтения метаданных. Обновите папку.".into());
    }
    Ok(())
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Query {
    pub offset: u64,
    pub limit: u32,
    pub search: String,
    pub root_id: Option<i64>,
    pub duration: String,
    pub size: String,
    pub oldest_first: bool,
    pub favorite_only: bool,
}
#[derive(Serialize)]
pub struct Day {
    pub day: Option<String>,
    pub count: u64,
}
#[derive(Serialize)]
pub struct Page {
    pub total: u64,
    pub items: Vec<Video>,
    pub groups: Vec<Day>,
}
pub fn list(database: &Path, q: &Query) -> Result<Page> {
    let db = open(database)?;
    let duration=match q.duration.as_str(){"short"=>"json_extract(v.details,'$.duration_ms')<60000","medium"=>"json_extract(v.details,'$.duration_ms')>=60000 AND json_extract(v.details,'$.duration_ms')<=300000","long"=>"json_extract(v.details,'$.duration_ms')>300000","unknown"=>"json_extract(v.details,'$.duration_ms') IS NULL",_=>"1"};
    let size = match q.size.as_str() {
        "small" => "v.size_bytes<104857600",
        "medium" => "v.size_bytes>=104857600 AND v.size_bytes<=1073741824",
        "large" => "v.size_bytes>1073741824",
        _ => "1",
    };
    let condition=format!("WHERE {AVAILABLE} AND (?1 IS NULL OR EXISTS(SELECT 1 FROM video_roots r WHERE r.video_id=v.id AND r.root_id=?1 AND r.available=1)) AND instr(lower(v.path),lower(?2))>0 AND (?3=0 OR v.favorite=1) AND ({duration}) AND ({size})");
    let total = db.query_row(
        &format!("SELECT count(*) FROM videos v {condition}"),
        params![q.root_id, q.search, q.favorite_only],
        |r| r.get::<_, i64>(0),
    )? as u64;
    let order = if q.oldest_first { "ASC" } else { "DESC" };
    let mut stmt=db.prepare(&format!("SELECT v.* FROM videos v {condition} ORDER BY (json_extract(v.details,'$.taken_at') IS NULL),json_extract(v.details,'$.taken_at') {order},v.id {order} LIMIT ?4 OFFSET ?5"))?;
    let items = stmt
        .query_map(
            params![
                q.root_id,
                q.search,
                q.favorite_only,
                q.limit.clamp(1, 120),
                q.offset.min(i64::MAX as u64) as i64
            ],
            row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let groups = if q.offset == 0 {
        let mut stmt=db.prepare(&format!("SELECT substr(json_extract(v.details,'$.taken_at'),1,10) AS day,count(*) FROM videos v {condition} GROUP BY day ORDER BY (day IS NULL),day {order}"))?;
        let rows = stmt
            .query_map(params![q.root_id, q.search, q.favorite_only], |r| {
                Ok(Day {
                    day: r.get(0)?,
                    count: r.get::<_, i64>(1)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    } else {
        vec![]
    };
    Ok(Page {
        total,
        items,
        groups,
    })
}
pub fn count(database: &Path) -> Result<u64> {
    Ok(open(database)?.query_row(
        &format!("SELECT count(*) FROM videos v WHERE {AVAILABLE}"),
        [],
        |r| r.get::<_, i64>(0),
    )? as u64)
}
pub fn pending(database: &Path, roots: &[i64], after: i64, force: bool) -> Result<Vec<Video>> {
    let ids = roots
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let db = open(database)?;
    // A saved poster failure is eligible on the next explicit scan, even when
    // its metadata is already ready. Merely opening the gallery does not retry it.
    let mut stmt=db.prepare(&format!("SELECT v.* FROM videos v WHERE v.id>?1 AND (?2 OR v.metadata_state='pending' OR json_extract(v.details,'$.poster_issue') IS NOT NULL) AND EXISTS(SELECT 1 FROM video_roots r WHERE r.video_id=v.id AND r.available=1 AND r.root_id IN ({ids})) ORDER BY v.id LIMIT 32"))?;
    let items = stmt
        .query_map(params![after, force], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(items)
}
pub fn favorite(database: &Path, id: i64, value: bool) -> Result<()> {
    get(database, id)?;
    open(database)?.execute(
        "UPDATE videos SET favorite=?1 WHERE id=?2",
        params![value, id],
    )?;
    Ok(())
}
