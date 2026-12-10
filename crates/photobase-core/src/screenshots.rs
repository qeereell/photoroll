//! Automatic multi-factor trigger detection, classification, and management of screenshots.
//! Evaluates filename patterns, directory paths, EXIF software tags, screen geometry,
//! and format while preserving user overrides and existing catalog immutability.

use crate::{catalog::{PhotoItem, PhotoDetails}, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const THRESHOLD: f32 = 0.50;

fn unsigned_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(index)?;
    u64::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenshotScore {
    pub is_screenshot: bool,
    pub score: f32,
    pub category: String, // "pc_windows" | "mobile_ios" | "mobile_android" | "other" | "unknown"
    pub triggers_matched: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotItem {
    pub photo: PhotoItem,
    pub score: f32,
    pub category: String,
    pub state: String, // "auto" | "manual_confirmed" | "manual_rejected"
    pub triggers_matched: Vec<String>,
    pub evaluated_at_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct ScreenshotPage {
    pub total: u64,
    pub offset: u64,
    pub items: Vec<ScreenshotItem>,
    pub count_by_category: CategoryCounts,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CategoryCounts {
    pub all: u64,
    pub pc_windows: u64,
    pub mobile_ios: u64,
    pub mobile_android: u64,
    pub other: u64,
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn open_connection(database: &Path) -> Result<Connection> {
    let connection = Connection::open(database)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    Ok(connection)
}

/// Evaluates multi-factor triggers for a photo candidate.
pub fn evaluate_screenshot(
    path: &Path,
    width: Option<u32>,
    height: Option<u32>,
    make: Option<&str>,
    model: Option<&str>,
    software: Option<&str>,
) -> ScreenshotScore {
    let mut score = 0.0f32;
    let mut triggers = Vec::new();
    let mut is_pc = false;
    let mut is_ios = false;
    let mut is_android = false;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();

    let path_str = path.to_string_lossy().to_lowercase().replace('\\', "/");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    // Trigger 1: Filename patterns (weight +0.45)
    let mut t1_matched = false;
    if file_name.starts_with("screenshot_")
        || file_name.starts_with("screen_capture_")
        || file_name.starts_with("screencap_")
        || file_name.starts_with("quickmemo+_")
    {
        score += 0.45;
        triggers.push("t1_mobile_filename".to_string());
        t1_matched = true;
        is_android = true;
    } else if file_name.starts_with("снимок экрана")
        || file_name.starts_with("скриншот")
        || file_name.starts_with("screenshot")
        || file_name.starts_with("screen shot")
        || file_name.starts_with("capture")
        || file_name.starts_with("snip")
        || file_name.starts_with("clip")
    {
        score += 0.45;
        triggers.push("t1_filename_pattern".to_string());
        t1_matched = true;
        is_pc = true;
    } else if (file_name.starts_with("img_") || file_name.starts_with("image_"))
        && ext == "png"
        && make.is_none()
    {
        score += 0.45;
        triggers.push("t1_ios_png_pattern".to_string());
        t1_matched = true;
        is_ios = true;
    }

    // Trigger 2: Directory paths (weight +0.40)
    if path_str.contains("/screenshots/")
        || path_str.contains("/снимки экрана/")
        || path_str.contains("/dcim/screenshots/")
        || path_str.contains("/pictures/screenshots/")
        || path_str.contains("/screencapture/")
        || path_str.contains("/captures/")
    {
        score += 0.40;
        triggers.push("t2_directory_path".to_string());
        if path_str.contains("/dcim/") {
            is_android = true;
        } else {
            is_pc = true;
        }
    }

    // Trigger 3: EXIF Metadata & Software tags
    if let Some(sw) = software {
        let sw_lower = sw.to_lowercase();
        if sw_lower.contains("snipping tool")
            || sw_lower.contains("ножницы")
            || sw_lower.contains("lightshot")
            || sw_lower.contains("sharex")
            || sw_lower.contains("greenshot")
            || sw_lower.contains("flameshot")
        {
            score += 0.55;
            triggers.push(format!("t3_software:{}", sw.trim()));
            is_pc = true;
        } else if sw_lower.contains("ios") || sw_lower.contains("macos") {
            score += 0.50;
            triggers.push(format!("t3_software:{}", sw.trim()));
            is_ios = true;
        } else if sw_lower.contains("android") {
            score += 0.50;
            triggers.push(format!("t3_software:{}", sw.trim()));
            is_android = true;
        }
    }

    // Absence of camera metadata (+0.20)
    let make_clean = make.map(|s| s.trim()).filter(|s| !s.is_empty());
    let model_clean = model.map(|s| s.trim()).filter(|s| !s.is_empty());

    if make_clean.is_none() && model_clean.is_none() && (width.is_some() || t1_matched) {
        score += 0.20;
        triggers.push("t3_no_camera_metadata".to_string());
    }

    // Penalty for real physical cameras (-0.60)
    if let Some(make_str) = make_clean {
        let m = make_str.to_lowercase();
        if m.contains("canon")
            || m.contains("nikon")
            || m.contains("sony")
            || m.contains("fujifilm")
            || m.contains("leica")
            || m.contains("olympus")
            || m.contains("panasonic")
            || m.contains("pentax")
            || m.contains("hasselblad")
            || m.contains("ricoh")
            || m.contains("gopro")
            || m.contains("dji")
        {
            score -= 0.60;
            triggers.push(format!("penalty_camera_make:{make_str}"));
        }
    }
    if let Some(model_str) = model_clean {
        let m = model_str.to_lowercase();
        if m.contains("eos")
            || m.contains("alpha")
            || m.contains("powershot")
            || m.contains("coolpix")
            || m.contains("lumix")
            || m.contains("x-t")
            || m.contains("ilce-")
        {
            score -= 0.60;
            triggers.push(format!("penalty_camera_model:{model_str}"));
        }
    }

    // Trigger 4: Screen geometry & resolutions (+0.35)
    if let (Some(w), Some(h)) = (width, height) {
        if w > 0 && h > 0 {
            let (min_dim, max_dim) = if w < h { (w, h) } else { (h, w) };

            // Exact PC monitor resolutions
            let pc_resolutions: &[(u32, u32)] = &[
                (1080, 1920), // 1080p
                (1440, 2560), // 1440p 2K
                (2160, 3840), // 4K UHD
                (768, 1366),  // Laptop
                (720, 1280),  // 720p HD
                (1200, 1920), // 16:10
                (1600, 2560), // 16:10 MacBook
                (1800, 2880), // 16:10 Retina
                (1440, 3440), // 21:9 UltraWide
                (1440, 5120), // 32:9 Super UltraWide
                (900, 1600),  (900, 1440), (800, 1280), (1024, 1280), (768, 1024),
            ];

            // Exact Smartphone resolutions
            let ios_resolutions: &[(u32, u32)] = &[
                (1170, 2532), // iPhone 12/13/14
                (1179, 2556), // iPhone 14 Pro/15/16
                (1290, 2796), // iPhone 14 Pro Max/15 Pro Max
                (1284, 2778), // iPhone 12/13 Pro Max
                (828, 1792),  // iPhone 11/XR
                (1242, 2688), // iPhone XS Max
                (1125, 2436), // iPhone X/XS/11 Pro
                (750, 1334),  // iPhone 6/7/8/SE
                (1080, 1920), // iPhone Plus
                (640, 1136),  // iPhone 5/SE1
            ];

            let android_resolutions: &[(u32, u32)] = &[
                (1080, 2400), (1080, 2340), (1440, 3120), (1440, 3200),
                (1080, 2460), (720, 1600),  (720, 1560),  (720, 1520),
                (1080, 2160), (1440, 2880), (1080, 2280),
            ];

            if pc_resolutions.contains(&(min_dim, max_dim)) {
                score += 0.35;
                triggers.push(format!("t4_pc_resolution:{w}x{h}"));
                is_pc = true;
            } else if ios_resolutions.contains(&(min_dim, max_dim)) {
                score += 0.35;
                triggers.push(format!("t4_ios_resolution:{w}x{h}"));
                is_ios = true;
            } else if android_resolutions.contains(&(min_dim, max_dim)) {
                score += 0.35;
                triggers.push(format!("t4_android_resolution:{w}x{h}"));
                is_android = true;
            } else {
                // Check common screen aspect ratios: 16:9, 16:10, 19.5:9, 20:9, 21:9
                let ratio = max_dim as f32 / min_dim as f32;
                let known_ratios = [
                    (16.0 / 9.0, "16:9"),
                    (16.0 / 10.0, "16:10"),
                    (19.5 / 9.0, "19.5:9"),
                    (20.0 / 9.0, "20:9"),
                    (21.0 / 9.0, "21:9"),
                ];
                for (target, name) in known_ratios {
                    if (ratio - target).abs() / target <= 0.012 {
                        score += 0.25;
                        triggers.push(format!("t4_aspect_ratio:{name}"));
                        break;
                    }
                }
            }
        }
    }

    // Trigger 5: Format PNG without camera EXIF (+0.15)
    if ext == "png" && make_clean.is_none() {
        score += 0.15;
        triggers.push("t5_png_format".to_string());
    }

    let clamped_score = score.clamp(0.0, 1.0);
    let is_screenshot = clamped_score >= THRESHOLD;

    let category = if !is_screenshot {
        "unknown".to_string()
    } else if is_ios {
        "mobile_ios".to_string()
    } else if is_android {
        "mobile_android".to_string()
    } else if is_pc {
        "pc_windows".to_string()
    } else {
        "other".to_string()
    };

    ScreenshotScore {
        is_screenshot,
        score: clamped_score,
        category,
        triggers_matched: triggers,
    }
}

/// Applies additive database schema for screenshots.
pub fn migrate(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        "BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS screenshots (
            photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
            content_revision INTEGER NOT NULL,
            is_screenshot INTEGER NOT NULL DEFAULT 0,
            score REAL NOT NULL DEFAULT 0.0,
            category TEXT NOT NULL DEFAULT 'unknown',
            state TEXT NOT NULL DEFAULT 'auto',
            triggers_matched TEXT NOT NULL DEFAULT '[]',
            evaluated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS screenshots_filter ON screenshots(is_screenshot, state);
        CREATE INDEX IF NOT EXISTS screenshots_category ON screenshots(category, is_screenshot, state);
        COMMIT;",
    )?;
    Ok(())
}

/// Evaluates pending photos that have not been scored yet, or whose revision changed.
pub fn sync_screenshots(connection: &Connection) -> Result<u64> {
    let mut trace = crate::catalog_trace::CatalogTrace::new("screenshots");
    trace.time("migrate", || migrate(connection))?;
    let read = trace.now();

    // Select candidate photos needing evaluation
    let mut stmt = connection.prepare(
        "SELECT p.id, p.path, p.content_revision, d.width, d.height, d.make, d.model
         FROM photos p
         LEFT JOIN photo_details d ON d.photo_id=p.id AND d.content_revision=p.content_revision
         LEFT JOIN screenshots s ON s.photo_id=p.id
         WHERE s.photo_id IS NULL OR (s.state='auto' AND s.content_revision<>p.content_revision)",
    )?;

    struct PendingPhoto {
        id: i64,
        path: PathBuf,
        revision: i64,
        width: Option<u32>,
        height: Option<u32>,
        make: Option<String>,
        model: Option<String>,
    }

    let pending: Vec<PendingPhoto> = stmt
        .query_map([], |row| {
            Ok(PendingPhoto {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                revision: row.get(2)?,
                width: row.get(3)?,
                height: row.get(4)?,
                make: row.get(5)?,
                model: row.get(6)?,
            })
        })?
        .filter_map(std::result::Result::ok)
        .collect();

    trace.record("read-pending", read);
    if pending.is_empty() {
        return Ok(0);
    }

    let now = current_time_ms();
    let tx = connection.unchecked_transaction()?;
    {
        let mut insert_stmt = tx.prepare_cached(
            "INSERT INTO screenshots(photo_id, content_revision, is_screenshot, score, category, state, triggers_matched, evaluated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 'auto', ?6, ?7)
             ON CONFLICT(photo_id) DO UPDATE SET
                 content_revision=excluded.content_revision,
                 is_screenshot=excluded.is_screenshot,
                 score=excluded.score,
                 category=excluded.category,
                 triggers_matched=excluded.triggers_matched,
                 evaluated_at_ms=excluded.evaluated_at_ms
             WHERE state='auto' AND screenshots.content_revision < excluded.content_revision",
        )?;

        let write = trace.now();
        for p in &pending {
            let eval = evaluate_screenshot(
                &p.path,
                p.width,
                p.height,
                p.make.as_deref(),
                p.model.as_deref(),
                None,
            );
            let triggers_json = serde_json::to_string(&eval.triggers_matched).unwrap_or_else(|_| "[]".to_string());
            insert_stmt.execute(params![
                p.id,
                p.revision,
                if eval.is_screenshot { 1 } else { 0 },
                eval.score,
                eval.category,
                triggers_json,
                now
            ])?;
        }
        trace.record("classify-and-write", write);
    }
    trace.time("commit", || tx.commit())?;
    Ok(pending.len() as u64)
}

/// Returns the total active count of screenshots for the sidebar badge.
pub fn screenshot_count(database: &Path) -> Result<u64> {
    let mut trace = crate::catalog_trace::CatalogTrace::new("screenshot-count");
    let connection = open_connection(database)?;
    trace.time("migrate", || migrate(&connection))?;
    let _ = sync_screenshots(&connection);
    let count: i64 = connection.query_row(
        "SELECT COUNT(*) FROM screenshots s
         JOIN photos p ON p.id=s.photo_id
         WHERE EXISTS (SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)
           AND ((s.is_screenshot=1 AND s.state != 'manual_rejected') OR s.state='manual_confirmed')",
        [],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as u64)
}

const COLUMNS: &str = "p.id,p.path,p.size_bytes,p.modified_ns,p.content_revision,
 COALESCE(f.favorite,0),d.width,d.height,d.taken_at,d.make,d.model,d.latitude,d.longitude,d.orientation,g.capture_day";
const JOINS: &str = " LEFT JOIN photo_preferences f ON f.photo_id=p.id
 LEFT JOIN photo_details d ON d.photo_id=p.id AND d.content_revision=p.content_revision ";

fn build_photo_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<PhotoItem> {
    let width: Option<u32> = row.get(6)?;
    let details = width.map(|w| PhotoDetails {
        width: w,
        height: row.get(7).unwrap_or(0),
        taken_at: row.get(8).unwrap_or(None),
        make: row.get(9).unwrap_or(None),
        model: row.get(10).unwrap_or(None),
        latitude: row.get(11).unwrap_or(None),
        longitude: row.get(12).unwrap_or(None),
        orientation: row.get(13).unwrap_or(1),
    });
    Ok(PhotoItem {
        source_stamp: None,
        stack: None,
        portrait_other_id: None,
        id: row.get(0)?,
        capture_day: row.get(14)?,
        path: PathBuf::from(row.get::<_, String>(1)?),
        size_bytes: unsigned_u64(row, 2)?,
        modified_ns: row.get(3)?,
        content_revision: row.get(4)?,
        favorite: row.get(5)?,
        details,
    })
}

/// Returns a paginated list of screenshots filtered by optional category.
pub fn list_screenshots(
    database: &Path,
    category: Option<&str>,
    offset: u64,
    limit: u32,
) -> Result<ScreenshotPage> {
    let connection = open_connection(database)?;
    migrate(&connection)?;
    let _ = sync_screenshots(&connection)?;

    let base_filter = "WHERE EXISTS (SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1)
      AND ((s.is_screenshot=1 AND s.state != 'manual_rejected') OR s.state='manual_confirmed')";

    // Compute category counts
    let mut counts = CategoryCounts::default();
    {
        let mut count_stmt = connection.prepare(
            &format!("SELECT s.category, COUNT(*) FROM screenshots s JOIN photos p ON p.id=s.photo_id {base_filter} GROUP BY s.category")
        )?;
        let rows = count_stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (cat, cnt) = row?;
            let ucnt = cnt.max(0) as u64;
            counts.all += ucnt;
            match cat.as_str() {
                "pc_windows" => counts.pc_windows += ucnt,
                "mobile_ios" => counts.mobile_ios += ucnt,
                "mobile_android" => counts.mobile_android += ucnt,
                _ => counts.other += ucnt,
            }
        }
    }

    let mut query_params: Vec<Value> = Vec::new();
    let category_sql = match category {
        Some("all") | None => "".to_string(),
        Some("pc_windows") => " AND s.category = 'pc_windows'".to_string(),
        Some("mobile") => " AND s.category IN ('mobile_ios', 'mobile_android')".to_string(),
        Some("mobile_ios") => " AND s.category = 'mobile_ios'".to_string(),
        Some("mobile_android") => " AND s.category = 'mobile_android'".to_string(),
        Some(other) => {
            query_params.push(Value::Text(other.to_string()));
            " AND s.category = ?".to_string()
        }
    };

    let total: i64 = connection.query_row(
        &format!("SELECT COUNT(*) FROM screenshots s JOIN photos p ON p.id=s.photo_id {base_filter} {category_sql}"),
        params_from_iter(query_params.iter()),
        |row| row.get(0),
    )?;

    query_params.push(Value::Integer(limit as i64));
    query_params.push(Value::Integer(offset as i64));

    let query_sql = format!(
        "SELECT {COLUMNS}, s.score, s.category, s.state, s.triggers_matched, s.evaluated_at_ms
         FROM screenshots s
         JOIN photos p ON p.id=s.photo_id
         JOIN photo_gallery g ON g.photo_id=p.id
         {JOINS}
         {base_filter}
         {category_sql}
         ORDER BY (g.capture_day IS NULL), g.capture_sort DESC, g.photo_id DESC
         LIMIT ? OFFSET ?"
    );

    let mut stmt = connection.prepare(&query_sql)?;
    let items_rows = stmt.query_map(params_from_iter(query_params.iter()), |row| {
        let photo = build_photo_item(row)?;
        let score: f32 = row.get(15)?;
        let category: String = row.get(16)?;
        let state: String = row.get(17)?;
        let triggers_json: String = row.get(18)?;
        let evaluated_at_ms: i64 = row.get(19)?;
        let triggers_matched: Vec<String> = serde_json::from_str(&triggers_json).unwrap_or_default();
        Ok(ScreenshotItem {
            photo,
            score,
            category,
            state,
            triggers_matched,
            evaluated_at_ms,
        })
    })?;

    let items = items_rows.collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(ScreenshotPage {
        total: total.max(0) as u64,
        offset,
        items,
        count_by_category: counts,
    })
}

/// Applies a user manual action to a screenshot record.
pub fn set_screenshot_action(database: &Path, photo_id: i64, action: &str) -> Result<()> {
    let connection = open_connection(database)?;
    migrate(&connection)?;

    match action {
        "mark_not_screenshot" => {
            connection.execute(
                "INSERT INTO screenshots(photo_id, content_revision, is_screenshot, score, category, state, triggers_matched, evaluated_at_ms)
                 VALUES (?1, (SELECT content_revision FROM photos WHERE id=?1), 0, 0.0, 'unknown', 'manual_rejected', '[]', ?2)
                 ON CONFLICT(photo_id) DO UPDATE SET is_screenshot=0, state='manual_rejected', evaluated_at_ms=?2",
                params![photo_id, current_time_ms()],
            )?;
        }
        "mark_as_screenshot" => {
            connection.execute(
                "INSERT INTO screenshots(photo_id, content_revision, is_screenshot, score, category, state, triggers_matched, evaluated_at_ms)
                 VALUES (?1, (SELECT content_revision FROM photos WHERE id=?1), 1, 1.0, 'other', 'manual_confirmed', '[]', ?2)
                 ON CONFLICT(photo_id) DO UPDATE SET is_screenshot=1, state='manual_confirmed', evaluated_at_ms=?2",
                params![photo_id, current_time_ms()],
            )?;
        }
        "reset_auto" => {
            struct ResetInfo {
                path: String,
                revision: i64,
                width: Option<u32>,
                height: Option<u32>,
                make: Option<String>,
                model: Option<String>,
            }
            let info: Option<ResetInfo> = connection
                .query_row(
                    "SELECT p.path, p.content_revision, d.width, d.height, d.make, d.model
                     FROM photos p
                     LEFT JOIN photo_details d ON d.photo_id=p.id AND d.content_revision=p.content_revision
                     WHERE p.id=?1",
                    params![photo_id],
                    |row| Ok(ResetInfo {
                        path: row.get(0)?,
                        revision: row.get(1)?,
                        width: row.get(2)?,
                        height: row.get(3)?,
                        make: row.get(4)?,
                        model: row.get(5)?,
                    }),
                )
                .optional()?;

            if let Some(r) = info {
                let eval = evaluate_screenshot(
                    Path::new(&r.path),
                    r.width,
                    r.height,
                    r.make.as_deref(),
                    r.model.as_deref(),
                    None,
                );
                let triggers_json = serde_json::to_string(&eval.triggers_matched).unwrap_or_else(|_| "[]".to_string());
                connection.execute(
                    "INSERT INTO screenshots(photo_id, content_revision, is_screenshot, score, category, state, triggers_matched, evaluated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'auto', ?6, ?7)
                     ON CONFLICT(photo_id) DO UPDATE SET
                         content_revision=excluded.content_revision,
                         is_screenshot=excluded.is_screenshot,
                         score=excluded.score,
                         category=excluded.category,
                         state='auto',
                         triggers_matched=excluded.triggers_matched,
                         evaluated_at_ms=excluded.evaluated_at_ms",
                    params![
                        photo_id,
                        r.revision,
                        if eval.is_screenshot { 1 } else { 0 },
                        eval.score,
                        eval.category,
                        triggers_json,
                        current_time_ms()
                    ],
                )?;
            }
        }
        _ => return Err(format!("Неизвестное действие над скриншотом: {action}").into()),
    }
    Ok(())
}

/// Retrieves the screenshot status for a specific photo.
pub fn get_screenshot_status(database: &Path, photo_id: i64) -> Result<Option<ScreenshotScore>> {
    let connection = open_connection(database)?;
    migrate(&connection)?;
    let result = connection.query_row(
        "SELECT is_screenshot, score, category, triggers_matched, state FROM screenshots WHERE photo_id=?1",
        params![photo_id],
        |row| {
            let is_screenshot_num: i32 = row.get(0)?;
            let score: f32 = row.get(1)?;
            let category: String = row.get(2)?;
            let triggers_json: String = row.get(3)?;
            let state: String = row.get(4)?;
            let triggers_matched: Vec<String> = serde_json::from_str(&triggers_json).unwrap_or_default();
            let effective_is_screenshot = match state.as_str() {
                "manual_confirmed" => true,
                "manual_rejected" => false,
                _ => is_screenshot_num == 1,
            };
            Ok(ScreenshotScore {
                is_screenshot: effective_is_screenshot,
                score,
                category,
                triggers_matched,
            })
        },
    ).optional()?;
    Ok(result)
}
