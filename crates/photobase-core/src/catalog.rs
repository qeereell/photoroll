use crate::{initialize, Result};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod places;

pub fn ensure_catalog(database: &Path) -> Result<()> {
    open_catalog_session(database).map(drop)
}

/// Keeps the catalog pager open between desktop jobs, without a read transaction.
/// This avoids closing, checkpointing and recreating the WAL when the last
/// short-lived command connection goes away.
pub fn open_catalog_session(database: &Path) -> Result<Connection> {
    if let Some(parent) = database.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let connection = Connection::open(database)?;
    initialize(&connection)?;
    Ok(connection)
}

pub(crate) fn open(database: &Path) -> Result<Connection> {
    let connection = Connection::open(database)?;
    connection.busy_timeout(Duration::from_secs(3))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    Ok(connection)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotoDetails {
    pub width: u32,
    pub height: u32,
    pub taken_at: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub orientation: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PhotoItem {
    pub id: i64,
    pub capture_day: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<crate::stacks::StackInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portrait_other_id: Option<i64>,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_ns: String,
    #[serde(skip)]
    pub source_stamp: Option<crate::source_stamp::SourceStamp>,
    pub content_revision: i64,
    pub favorite: bool,
    pub details: Option<PhotoDetails>,
}

#[derive(Debug, Serialize)]
pub struct PhotoPage {
    pub total: u64,
    pub offset: u64,
    pub items: Vec<PhotoItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PhotoRoot {
    pub id: i64,
    pub path: PathBuf,
    pub count: u64,
    pub video_count: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GalleryQuery {
    pub offset: u64,
    pub limit: u32,
    pub search: String,
    pub search_content: bool,
    pub favorite_only: bool,
    pub oldest_first: bool,
    pub root_id: Option<i64>,
    pub person_id: Option<i64>,
    pub person_ids: Vec<i64>,
    pub year: Option<u32>,
    pub month: Option<u32>,
    pub capture_day: Option<String>,
    pub camera: Option<String>,
    pub place_id: Option<i64>,
    pub group_similar: bool,
    pub collapse_portraits: bool,
    pub stack_id: Option<i64>,
    pub people_epoch: Option<String>,
    pub root_path: Option<String>,
    pub hide_screenshots: bool,
    pub screenshot_category: Option<String>,
    pub event_id: Option<i64>,
    pub album_id: Option<i64>,
    pub bounds: Option<places::Bounds>,
}

const COLUMNS: &str = "p.id,p.path,p.size_bytes,p.modified_ns,p.content_revision,
 COALESCE(f.favorite,0),d.width,d.height,d.taken_at,d.make,d.model,d.latitude,d.longitude,d.orientation,g.capture_day";
const JOINS: &str = " LEFT JOIN photo_preferences f ON f.photo_id=p.id
 LEFT JOIN photo_details d ON d.photo_id=p.id AND d.content_revision=p.content_revision ";
const FILTER_JOINS: &str = " LEFT JOIN photo_preferences f ON f.photo_id=p.id ";

fn columns() -> String {
    format!("{COLUMNS},(SELECT CASE WHEN pp.blurred_id=p.id THEN pp.sharp_id ELSE pp.blurred_id END
        FROM portrait_pairs pp {} WHERE pp.blurred_id=p.id OR pp.sharp_id=p.id)",
        crate::portraits::CURRENT) + ",p.source_stamp"
}

fn unsigned(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn photo_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PhotoItem> {
    let width: Option<u32> = row.get(6)?;
    let details = match width {
        Some(width) => Some(PhotoDetails {
            width,
            height: row.get(7)?,
            taken_at: row.get(8)?,
            make: row.get(9)?,
            model: row.get(10)?,
            latitude: row.get(11)?,
            longitude: row.get(12)?,
            orientation: row.get(13)?,
        }),
        None => None,
    };
    Ok(PhotoItem {
        stack: None,
        portrait_other_id: row.get(15)?,
        id: row.get(0)?,
        capture_day: row.get(14)?,
        path: PathBuf::from(row.get::<_, String>(1)?),
        size_bytes: unsigned(row, 2)?,
        modified_ns: row.get(3)?,
        source_stamp: row.get(16)?,
        content_revision: row.get(4)?,
        favorite: row.get(5)?,
        details,
    })
}

fn filtered(
    connection: &Connection,
    database: &Path,
    query: &GalleryQuery,
) -> Result<(String, Vec<rusqlite::types::Value>)> {
    use rusqlite::types::Value;
    if query.person_ids.len() > 32 {
        return Err("Выберите не более 32 людей".into());
    }
    if query.year.is_some_and(|y| !(1..=9999).contains(&y))
        || query.month.is_some_and(|m| !(1..=12).contains(&m))
        || (query.month.is_some() && query.year.is_none())
    {
        return Err("Некорректный период".into());
    }
    let mut people = query.person_ids.clone();
    people.extend(query.person_id);
    people.sort_unstable();
    people.dedup();
    if !people.is_empty() {
        if query.people_epoch.is_some() && !database.with_file_name("faces.sqlite").is_file() {
            return Err(
                "База людей недоступна. Выберите людей заново в условиях Smart-папки.".into(),
            );
        }
        connection.execute(
            "ATTACH DATABASE ?1 AS identities",
            [database
                .with_file_name("faces.sqlite")
                .to_string_lossy()
                .as_ref()],
        )?;
    }
    crate::smart_folders::guard(connection, database, query)?;
    let mut args: Vec<Value> = vec![];
    let mut sql = String::from(
        " WHERE EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id",
    );
    if query.album_id.is_none() {
        sql.push_str(" AND r.available=1");
    }
    if let Some(id) = query.root_id {
        sql.push_str(" AND r.root_id=?");
        args.push(id.into());
    }
    if let Some(path) = &query.root_path {
        sql.push_str(" AND EXISTS(SELECT 1 FROM roots source_root WHERE source_root.id=r.root_id AND source_root.path=?)");
        args.push(path.clone().into());
    }
    sql.push(')');
    if let Some(album_id) = query.album_id {
        // Keep offline members visible and editable in their manual album.
        sql.push_str(" AND p.id IN (SELECT photo_id FROM album_photos WHERE album_id=?)");
        args.push(album_id.into());
    }
    if let Some(event_id)=query.event_id { sql.push_str(" AND EXISTS(SELECT 1 FROM event_photos ep WHERE ep.event_id=? AND ep.photo_id=p.id)"); args.push(event_id.into()); }
    if let Some(stack) = query.stack_id {
        sql.push_str(" AND p.id IN (SELECT m.photo_id FROM burst_members m JOIN burst_features bf ON bf.photo_id=m.photo_id AND bf.revision=m.revision WHERE m.burst_id=? AND m.revision=p.content_revision AND bf.pipeline=?)");
        args.push(stack.into());
        args.push(crate::stacks::PIPELINE.into());
    }
    if query.favorite_only {
        sql.push_str(" AND f.favorite=1");
    }
    if query.hide_screenshots {
        sql.push_str(" AND NOT EXISTS(SELECT 1 FROM screenshots s WHERE s.photo_id=p.id AND ((s.is_screenshot=1 AND s.state != 'manual_rejected') OR s.state='manual_confirmed'))");
    }
    if let Some(category) = &query.screenshot_category {
        sql.push_str(" AND EXISTS(SELECT 1 FROM screenshots s WHERE s.photo_id=p.id AND ((s.is_screenshot=1 AND s.state != 'manual_rejected') OR s.state='manual_confirmed')");
        match category.as_str() {
            "all" => {}
            "mobile" => sql.push_str(" AND s.category IN ('mobile_ios','mobile_android')"),
            "pc_windows" | "other" | "mobile_ios" | "mobile_android" => {
                sql.push_str(" AND s.category=?");
                args.push(category.clone().into());
            }
            _ => return Err("Неизвестная категория скриншотов".into()),
        }
        sql.push(')');
    }
    if !query.search.trim().is_empty() {
        sql.push_str(" AND (p.path LIKE ? ESCAPE '\\'");
        args.push(
            format!(
                "%{}%",
                query
                    .search
                    .trim()
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
            .into(),
        );
        if let Some(mask) = query.search_content.then(|| crate::objects::search_mask(&query.search)).flatten() {
            sql.push_str(" OR EXISTS(SELECT 1 FROM photo_objects o WHERE o.photo_id=p.id
                AND o.revision=p.content_revision AND o.pipeline=? AND (o.labels & ?)=?)");
            args.push(crate::objects::PIPELINE.into());
            args.push(mask.into());
            args.push(mask.into());
        }
        sql.push(')');
    }
    if let Some(day) = &query.capture_day {
        sql.push_str(" AND g.capture_day=?");
        args.push(day.clone().into());
    }
    if let Some(year) = query.year {
        let prefix = query
            .month
            .map(|m| format!("{year:04}-{m:02}"))
            .unwrap_or_else(|| format!("{year:04}"));
        sql.push_str(" AND g.capture_day>=? AND g.capture_day<?");
        args.push(prefix.clone().into());
        args.push(format!("{prefix}~").into());
    }
    if let Some(camera) = &query.camera {
        sql.push_str(" AND g.camera=? COLLATE NOCASE");
        args.push(camera.clone().into());
    }
    if let Some(id) = query.place_id {
        sql.push_str(" AND g.place_id=?");
        args.push(id.into());
    }
    for person in people {
        sql.push_str(" AND EXISTS(SELECT 1 FROM identities.face_anchors n WHERE n.person_id=? AND n.path=p.path AND n.current=1 AND n.not_face=0 AND n.content_revision=p.content_revision AND n.size_bytes=p.size_bytes AND n.modified_ns=p.modified_ns)");
        args.push(person.into());
    }
    if query.collapse_portraits
        && connection.query_row("SELECT EXISTS(SELECT 1 FROM portrait_pairs)", [], |r| r.get::<_, bool>(0))?
    {
        // Hide the secondary version only when the preferred file also matches
        // the complete query. Narrow the lookup to the linked member by ID.
        use crate::portraits::CURRENT;
        sql.push_str(&format!(" AND NOT EXISTS(SELECT 1 FROM portrait_pairs pp {CURRENT}
            WHERE (pp.blurred_id=p.id OR pp.sharp_id=p.id) AND pp.preferred_id<>p.id
            AND EXISTS(SELECT 1 FROM photos p JOIN photo_gallery g ON g.photo_id=p.id {FILTER_JOINS}
                {sql} AND p.id=pp.preferred_id
                AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)))"));
        args.extend_from_within(..);
    }
    Ok((sql, args))
}
fn order(query: &GalleryQuery) -> &'static str {
    if query.capture_day.is_some() {
        return if query.oldest_first { "g.capture_sort ASC,g.photo_id ASC" }
            else { "g.capture_sort DESC,g.photo_id DESC" };
    }
    if query.oldest_first {
        "(g.capture_day IS NULL),g.capture_sort ASC,g.photo_id ASC"
    } else {
        "(g.capture_day IS NULL),g.capture_sort DESC,g.photo_id DESC"
    }
}
fn source(query: &GalleryQuery) -> String {
    if let Some(bounds) = query.bounds {
        return places::source(bounds);
    }
    if let Some(id) = query.stack_id {
        // A series is bounded to 64 members. Start at its membership index,
        // rather than scanning the archive date index to find its neighbors.
        let pipeline = crate::stacks::PIPELINE;
        return format!("burst_members selected JOIN photos p ON p.id=selected.photo_id AND selected.revision=p.content_revision AND selected.burst_id={id} JOIN burst_features bf ON bf.photo_id=p.id AND bf.revision=p.content_revision AND bf.pipeline={pipeline} JOIN photo_gallery g ON g.photo_id=p.id {FILTER_JOINS}");
    }
    format!(
        "photo_gallery g INDEXED BY {} JOIN photos p ON p.id=g.photo_id {FILTER_JOINS}",
        if query.capture_day.is_some() {
            "gallery_burst_time"
        } else if query.oldest_first {
            "gallery_old"
        } else {
            "gallery_new"
        }
    )
}

#[derive(Debug, Serialize)]
pub struct MemoryDay {
    day: String,
    years: i64,
    count: i64,
    cover_id: i64,
    cover_revision: i64,
}

pub fn memory_days(database: &Path, today: &str) -> Result<Vec<MemoryDay>> {
    let db = open(database)?;
    // Construct exact calendar keys. A non-leap target's February 29 can
    // never match a validated capture_day, so no anniversary is shifted.
    let mut stmt = db.prepare(
        "WITH ages(years) AS (VALUES (1),(3),(5),(10),(15)),
         matches AS (
           SELECT g.capture_day AS day,count(*) AS n,min(g.photo_id) AS cover
           FROM photo_gallery g INDEXED BY gallery_day
           WHERE g.capture_day IN (
             SELECT printf('%04d',cast(substr(?1,1,4) AS INTEGER)-years)||substr(?1,5) FROM ages)
           AND EXISTS (SELECT 1 FROM root_files r WHERE r.photo_id=g.photo_id AND r.available=1)
           GROUP BY g.capture_day)
         SELECT day,cast(substr(?1,1,4) AS INTEGER)-cast(substr(day,1,4) AS INTEGER),
                n,cover,p.content_revision
         FROM matches JOIN photos p ON p.id=cover ORDER BY day DESC"
    )?;
    let rows = stmt.query_map([today], |r| Ok(MemoryDay {
        day: r.get(0)?, years: r.get(1)?, count: r.get(2)?,
        cover_id: r.get(3)?, cover_revision: r.get(4)?,
    }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn list_photos(database: &Path, query: &GalleryQuery) -> Result<PhotoPage> {
    if let Some(bounds) = query.bounds {
        bounds.validate()?;
    }
    if query.bounds.is_none() && query.group_similar && query.stack_id.is_none() {
        return list_stacked(database, query);
    }
    let connection = open(database)?;
    let (condition, args) = filtered(&connection, database, query)?;
    photo_page(&connection, query, &condition, args, None)
}

fn photo_page(
    connection: &Connection,
    query: &GalleryQuery,
    condition: &str,
    mut args: Vec<rusqlite::types::Value>,
    known_total: Option<u64>,
) -> Result<PhotoPage> {
    let total = if let Some(total) = known_total {
        total
    } else if query.offset == 0 {
        let count_source = query.bounds.map(places::source).unwrap_or_else(||
            format!("photo_gallery g JOIN photos p ON p.id=g.photo_id {FILTER_JOINS}"));
        connection.query_row(&format!("SELECT count(*) FROM {count_source} {condition}"),rusqlite::params_from_iter(args.iter()),|r|unsigned(r,0))?
    } else {
        0
    };
    // Only the requested <=200 rows cross IPC. OFFSET traverses the narrow sorted index.
    let sql = format!(
        "WITH page AS (SELECT p.id FROM {} {condition} ORDER BY {} LIMIT ? OFFSET ?) SELECT {} FROM page JOIN photos p ON p.id=page.id JOIN photo_gallery g ON g.photo_id=p.id {JOINS} ORDER BY {}",
        source(query),
        order(query),
        columns(),
        order(query)
    );
    args.push(i64::from(query.limit.clamp(1, 200)).into());
    args.push(i64::try_from(query.offset)?.into());
    let mut stmt = connection.prepare(&sql)?;
    let items = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), photo_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(PhotoPage {
        total,
        offset: query.offset,
        items,
    })
}

#[derive(Debug, Serialize)]
pub struct DayGroup {
    pub day: Option<String>,
    pub count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub originals: Option<u64>,
}
pub fn gallery_groups(database: &Path, query: &GalleryQuery) -> Result<Vec<DayGroup>> {
    if query.group_similar && query.stack_id.is_none() {
        return stacked_groups(database, query);
    }
    let connection = open(database)?;
    let (condition, args) = filtered(&connection, database, query)?;
    let sql=format!("SELECT g.capture_day,count(*) FROM photo_gallery g JOIN photos p ON p.id=g.photo_id {FILTER_JOINS} {condition} GROUP BY g.capture_day ORDER BY (g.capture_day IS NULL),g.capture_day {}",if query.oldest_first{"ASC"}else{"DESC"});
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(DayGroup {
                originals: None,
                day: r.get(0)?,
                count: unsigned(r, 1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// Filtering precedes collapse. Permanent cover and temporary query cover are
// independent. Only narrow metadata is ranked; pixels never enter this query.
fn stack_cte(query: &GalleryQuery, condition: &str) -> String {
    let distinct = if query.collapse_portraits {
        format!("WHERE NOT EXISTS(SELECT 1 FROM portrait_pairs pp {} JOIN valid preferred
            ON preferred.photo_id=pp.preferred_id AND preferred.burst_id=v.burst_id
            WHERE (pp.blurred_id=v.photo_id OR pp.sharp_id=v.photo_id) AND pp.preferred_id<>v.photo_id)",
            crate::portraits::CURRENT)
    } else {
        String::new()
    };
    format!("WITH valid AS ({}), cover_rank AS (SELECT *,count(*) OVER(PARTITION BY burst_id) total,row_number() OVER(PARTITION BY burst_id ORDER BY manual_order DESC,(photo_id=cover_id) DESC,quality DESC,photo_id ASC) cr FROM valid v {distinct}), covers AS (SELECT burst_id,photo_id cover_id,total FROM cover_rank WHERE cr=1 AND total>1), matched AS (SELECT p.id,g.capture_day,g.capture_sort,c.burst_id,c.cover_id,c.total,coalesce(v.quality,0) quality FROM {} LEFT JOIN valid v ON v.photo_id=p.id LEFT JOIN covers c ON c.burst_id=v.burst_id {condition}), ranked AS (SELECT *,count(*) OVER(PARTITION BY coalesce(-burst_id,id)) matching,row_number() OVER(PARTITION BY coalesce(-burst_id,id) ORDER BY (id=cover_id) DESC,quality DESC,id ASC) rn FROM matched), visible AS (SELECT * FROM ranked WHERE rn=1)",crate::stacks::members_sql(),source(query))
}
fn list_stacked(database: &Path, query: &GalleryQuery) -> Result<PhotoPage> {
    let db = open(database)?;
    let (condition, mut args) = filtered(&db, database, query)?;
    let cte = stack_cte(query, &condition);
    let total = if query.offset == 0 {
        db.query_row(
            &format!("SELECT count(*) FROM photo_gallery g JOIN photos p ON p.id=g.photo_id {FILTER_JOINS} {condition}"),
            rusqlite::params_from_iter(args.iter()),
            |r| unsigned(r, 0),
        )?
    } else {
        0
    };
    let direction = if query.oldest_first { "ASC" } else { "DESC" };
    let sql=format!("{cte}, page AS (SELECT * FROM visible ORDER BY (capture_day IS NULL),capture_sort {direction},id {direction} LIMIT ? OFFSET ?) SELECT {},page.burst_id,page.total,page.matching,page.cover_id FROM page JOIN photos p ON p.id=page.id JOIN photo_gallery g ON g.photo_id=p.id {JOINS} ORDER BY {}",columns(),order(query));
    args.push(i64::from(query.limit.clamp(1, 200)).into());
    args.push(i64::try_from(query.offset)?.into());
    let mut stmt = db.prepare(&sql)?;
    let items = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            let mut p = photo_row(r)?;
            if let Some(id) = r.get::<_, Option<i64>>(17)? {
                p.stack = Some(crate::stacks::StackInfo {
                    id,
                    total: unsigned(r, 18)?,
                    matching: unsigned(r, 19)?,
                    cover_id: r.get(20)?,
                });
            }
            Ok(p)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(PhotoPage {
        total,
        offset: query.offset,
        items,
    })
}
fn stacked_groups(database: &Path, query: &GalleryQuery) -> Result<Vec<DayGroup>> {
    let db = open(database)?;
    let (condition, args) = filtered(&db, database, query)?;
    let sql=format!("{} SELECT capture_day,count(*),sum(matching) FROM visible GROUP BY capture_day ORDER BY (capture_day IS NULL),capture_day {}",stack_cte(query,&condition),if query.oldest_first{"ASC"}else{"DESC"});
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(DayGroup {
                day: r.get(0)?,
                count: unsigned(r, 1)?,
                originals: Some(unsigned(r, 2)?),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[derive(Debug, Serialize)]
pub struct FilterOption {
    pub value: String,
    pub label: String,
    pub count: u64,
}
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct OptionsQuery {
    pub kind: String,
    pub search: String,
    pub offset: u32,
    pub year: Option<u32>,
}
pub fn gallery_options(database: &Path, query: &OptionsQuery) -> Result<Vec<FilterOption>> {
    let connection = open(database)?;
    // Facets describe the available catalog, independent of active filters, so a
    // temporarily empty combination never hides the option needed to recover.
    let (value, label, extra) = match query.kind.as_str() {
        "years" => (
            "substr(g.capture_day,1,4)",
            "substr(g.capture_day,1,4)",
            "g.capture_day IS NOT NULL".to_string(),
        ),
        "months" => (
            "substr(g.capture_day,6,2)",
            "substr(g.capture_day,6,2)",
            format!(
                "substr(g.capture_day,1,4)='{:04}'",
                query
                    .year
                    .filter(|y| (1..=9999).contains(y))
                    .ok_or("Выберите год")?
            ),
        ),
        "cameras" => ("g.camera", "g.camera", "g.camera<>''".into()),
        "places" => (
            "CAST(g.place_id AS TEXT)",
            "g.place_name",
            "g.place_id IS NOT NULL".into(),
        ),
        _ => return Err("Неизвестный фильтр".into()),
    };
    let pattern = format!(
        "%{}%",
        query
            .search
            .trim()
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let geo = if query.kind == "places" {
        let geo = crate::geography::dictionary();
        connection.execute(
            "ATTACH DATABASE ?1 AS geo",
            [geo.to_string_lossy().as_ref()],
        )?;
        " LEFT JOIN geo.cities c ON c.id=g.place_id "
    } else {
        ""
    };
    let search = if query.kind == "places" {
        "c.search"
    } else {
        label
    };
    let limit = if query.kind == "years" { 10000 } else { 101 };
    let sql=format!("SELECT {value},{label},count(*) FROM photo_gallery g JOIN photos p ON p.id=g.photo_id {geo} WHERE {extra} AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1) AND (?1='%%' OR {search} LIKE ?1 ESCAPE '\\') GROUP BY {value} COLLATE NOCASE ORDER BY {label} COLLATE NOCASE {} LIMIT {limit} OFFSET ?2",if query.kind=="years"{"DESC"}else{"ASC"});
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt
        .query_map(params![pattern, query.offset], |r| {
            Ok(FilterOption {
                value: r.get(0)?,
                label: r.get(1)?,
                count: unsigned(r, 2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get_photo(database: &Path, id: i64) -> Result<PhotoItem> {
    photo_on(&open(database)?, id)?.ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
}

pub(crate) fn photo_on(connection: &Connection, id: i64) -> Result<Option<PhotoItem>> {
    Ok(connection.query_row(
        &format!("SELECT {} FROM photos p JOIN photo_gallery g ON g.photo_id=p.id {JOINS} WHERE p.id=?1 AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)", columns()),
        [id],photo_row).optional()?)
}

/// Return selected original IDs that still belong to an available library root.
/// Chunking stays below SQLite's bind-parameter limit for large range selections.
pub fn existing_photo_ids(database: &Path, ids: &[i64]) -> Result<Vec<i64>> {
    let connection = open(database)?;
    let mut existing = Vec::new();
    for chunk in ids.chunks(500) {
        if chunk.is_empty() {
            continue;
        }
        let marks = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT p.id FROM photos p WHERE p.id IN ({marks}) AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)");
        let mut statement = connection.prepare(&sql)?;
        existing.extend(
            statement
                .query_map(params_from_iter(chunk.iter()), |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<i64>>>()?,
        );
    }
    Ok(existing)
}

#[derive(Debug, Serialize)]
pub struct PhotoNeighbors {
    pub previous: Option<PhotoItem>,
    pub next: Option<PhotoItem>,
}
pub fn photo_neighbors(database: &Path, id: i64, query: &GalleryQuery) -> Result<PhotoNeighbors> {
    if let Some(bounds) = query.bounds {
        bounds.validate()?;
    }
    let mut connection = open(database)?;
    let (condition, args) = filtered(&connection, database, query)?;
    let tx = connection.transaction()?;
    let mut other = None;
    if query.collapse_portraits {
        other = tx.query_row(
            &format!("SELECT CASE WHEN pp.blurred_id=?1 THEN pp.sharp_id ELSE pp.blurred_id END
                FROM portrait_pairs pp {} WHERE pp.blurred_id=?1 OR pp.sharp_id=?1", crate::portraits::CURRENT),
            [id], |r| r.get(0),
        ).optional()?;
    }
    // The viewer may still be anchored to the previous representative after
    // saving a preference. Re-anchor only to a member visible in this query.
    let id = if let Some(other) = other {
        let mut bind = args.clone();
        bind.extend([id.into(), rusqlite::types::Value::Integer(other)]);
        tx.query_row(
            &format!("SELECT p.id FROM photos p JOIN photo_gallery g ON g.photo_id=p.id {FILTER_JOINS}
                {condition} AND p.id IN (?,?)"),
            params_from_iter(bind.iter()), |r| r.get(0),
        ).optional()?.unwrap_or(id)
    } else { id };
    let (unknown, sort): (bool, String) = tx.query_row(
        "SELECT capture_day IS NULL,capture_sort FROM photo_gallery WHERE photo_id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let neighbor = |next: bool| -> Result<Option<PhotoItem>> {
        let asc = if next {
            query.oldest_first
        } else {
            !query.oldest_first
        };
        let comparison = if asc { ">" } else { "<" };
        let unknown_comparison = if next { ">" } else { "<" };
        let mut params = args.clone();
        params.extend([unknown.into(), sort.clone().into(), id.into()]);
        let seek = GalleryQuery {
            oldest_first: asc,
            ..query.clone()
        };
        let direction = if asc { "ASC" } else { "DESC" };
        let sql=format!("SELECT p.id FROM {} {condition} AND (g.capture_day IS NULL)=? AND (g.capture_sort,g.photo_id) {comparison} (?,?) ORDER BY g.capture_sort {direction},g.photo_id {direction} LIMIT 1",source(&seek));
        let mut candidate: Option<i64> = tx
            .query_row(&sql, rusqlite::params_from_iter(params.iter()), |r| {
                r.get(0)
            })
            .optional()?;
        if candidate.is_none() {
            let mut params = args.clone();
            params.push(unknown.into());
            let sql=format!("SELECT p.id FROM {} {condition} AND (g.capture_day IS NULL) {unknown_comparison} ? ORDER BY (g.capture_day IS NULL) {},g.capture_sort {direction},g.photo_id {direction} LIMIT 1",source(&seek),if next{"ASC"}else{"DESC"});
            candidate = tx
                .query_row(&sql, rusqlite::params_from_iter(params.iter()), |r| {
                    r.get(0)
                })
                .optional()?;
        }
        candidate.map(|id|tx.query_row(&format!("SELECT {} FROM photos p JOIN photo_gallery g ON g.photo_id=p.id {JOINS} WHERE p.id=?1",columns()),[id],photo_row).map_err(Into::into)).transpose()
    };
    Ok(PhotoNeighbors {
        previous: neighbor(false)?,
        next: neighbor(true)?,
    })
}

pub fn list_roots(database: &Path) -> Result<Vec<PhotoRoot>> {
    let connection = open(database)?;
    let mut statement = connection.prepare("SELECT r.id,r.path,COUNT(f.photo_id),(SELECT COUNT(*) FROM video_roots vr WHERE vr.root_id=r.id AND vr.available=1) FROM roots r LEFT JOIN root_files f ON f.root_id=r.id AND f.available=1 GROUP BY r.id ORDER BY r.path")?;
    let roots = statement
        .query_map([], |row| {
            Ok(PhotoRoot {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                count: unsigned(row, 2)?,
                video_count: unsigned(row, 3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(roots)
}

pub fn set_favorite(database: &Path, id: i64, favorite: bool) -> Result<()> {
    get_photo(database, id)?;
    open(database)?.execute("INSERT INTO photo_preferences(photo_id,favorite) VALUES (?1,?2) ON CONFLICT(photo_id) DO UPDATE SET favorite=excluded.favorite",params![id,favorite])?;
    Ok(())
}

pub fn save_details(database: &Path, photo: &PhotoItem, details: &PhotoDetails) -> Result<bool> {
    let place = match (details.latitude, details.longitude) {
        (Some(lat), Some(lon)) => crate::geography::nearest(&crate::geography::open()?, lat, lon)?,
        _ => None,
    };
    let mut trace = crate::catalog_trace::CatalogTrace::new("photo-details");
    let mut connection = open(database)?;
    // Reserve the writer before reading the revision. Two deferred transactions can
    // both read, then fail their read-to-write upgrade without invoking busy_timeout.
    // BEGIN IMMEDIATE waits first and reads the revision after the previous commit.
    let tx = trace.time("writer", || connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate))?;
    let write = trace.now();
    let current: Option<i64> = tx
        .query_row(
            "SELECT content_revision FROM photos WHERE id=?1",
            [photo.id],
            |row| row.get(0),
        )
        .optional()?;
    if current != Some(photo.content_revision) {
        return Ok(false);
    }
    tx.execute("INSERT INTO photo_details(photo_id,content_revision,width,height,taken_at,make,model,latitude,longitude,orientation)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(photo_id) DO UPDATE SET content_revision=excluded.content_revision,
        width=excluded.width,height=excluded.height,taken_at=excluded.taken_at,make=excluded.make,model=excluded.model,
        latitude=excluded.latitude,longitude=excluded.longitude,orientation=excluded.orientation",
        params![photo.id,photo.content_revision,details.width,details.height,details.taken_at,details.make,details.model,details.latitude,details.longitude,details.orientation])?;
    tx.execute(
        "UPDATE photos SET metadata_state='ready' WHERE id=?1",
        [photo.id],
    )?;
    let eval = crate::screenshots::evaluate_screenshot(
        &photo.path,
        Some(details.width),
        Some(details.height),
        details.make.as_deref(),
        details.model.as_deref(),
        None,
    );
    let triggers_json = serde_json::to_string(&eval.triggers_matched).unwrap_or_else(|_| "[]".to_string());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    tx.execute(
        "INSERT INTO screenshots(photo_id, content_revision, is_screenshot, score, category, state, triggers_matched, evaluated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, 'auto', ?6, ?7)
         ON CONFLICT(photo_id) DO UPDATE SET
             content_revision=excluded.content_revision,
             is_screenshot=excluded.is_screenshot,
             score=excluded.score,
             category=excluded.category,
             triggers_matched=excluded.triggers_matched,
             evaluated_at_ms=excluded.evaluated_at_ms
         WHERE state='auto'",
        params![
            photo.id,
            photo.content_revision,
            if eval.is_screenshot { 1 } else { 0 },
            eval.score,
            eval.category,
            triggers_json,
            now
        ],
    )?;
    if let Some(place) = place {
        tx.execute("UPDATE photo_gallery SET place_id=?2,place_name=?3,place_distance_km=?4 WHERE photo_id=?1",params![photo.id,place.id,place.name,place.distance])?;
    }
    trace.record("write", write);
    trace.time("commit", || tx.commit())?;
    Ok(true)
}

pub fn setting(database: &Path, key: &str) -> Result<Option<String>> {
    Ok(open(database)?
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

pub fn set_setting(database: &Path, key: &str, value: &str) -> Result<()> {
    if key.len() > 100 || value.len() > 16_384 {
        return Err("Setting is too large".into());
    }
    open(database)?.execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
    Ok(())
}
