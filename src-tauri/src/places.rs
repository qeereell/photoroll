use crate::{error, AppState};
use photobase_core::{
    catalog::{places, GalleryQuery},
    geography,
};
use reqwest::header::{self, HeaderMap};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    path::PathBuf,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{ipc::Response, State};

const TILE_LIMIT: usize = 512 * 1024;
const CACHE_LIMIT: i64 = 48 * 1024 * 1024;
const WEEK: i64 = 7 * 24 * 3600;

static CLIENT: LazyLock<Result<reqwest::Client, reqwest::Error>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(concat!("PhotoRoll/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(6))
        .build()
});

#[tauri::command]
pub async fn places_search(text: String) -> Result<Vec<geography::City>, String> {
    blocking(move || geography::search(&text).map_err(error)).await
}

#[tauri::command]
pub async fn places_extent(
    state: State<'_, AppState>,
    query: GalleryQuery,
) -> Result<Option<places::Bounds>, String> {
    let database = state.database.clone();
    blocking(move || places::extent(&database, query).map_err(error)).await
}

#[tauri::command]
pub async fn places_viewport(
    state: State<'_, AppState>,
    query: GalleryQuery,
    columns: u32,
    rows: u32,
) -> Result<places::Viewport, String> {
    let database = state.database.clone();
    blocking(move || places::viewport(&database, query, columns, rows).map_err(error)).await
}

#[tauri::command]
pub fn places_open_external(
    site: &str,
    latitude: Option<f64>,
    longitude: Option<f64>,
) -> Result<(), String> {
    let url = match site {
        "osm" => "https://www.openstreetmap.org/copyright".to_owned(),
        "yandex" => {
            let lat = latitude
                .filter(|lat| (-90. ..=90.).contains(lat))
                .ok_or("Некорректная широта")?;
            let lon = longitude
                .filter(|lon| (-180. ..=180.).contains(lon))
                .ok_or("Некорректная долгота")?;
            format!("https://yandex.ru/maps/?ll={lon:.7}%2C{lat:.7}&pt={lon:.7}%2C{lat:.7}&z=17")
        }
        _ => return Err("Неизвестный адрес карты".into()),
    };
    crate::support::open_destination(&url)
        .map_err(|()| "Не удалось открыть карту в браузере".into())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(error)?
}

fn cache_path(state: &AppState) -> PathBuf {
    state.cache.with_file_name("map-tiles.sqlite")
}

fn cache(path: PathBuf) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(2))?;
    // Payload eviction leaves room for SQLite page overhead up to the file cap.
    db.execute_batch(
        "PRAGMA auto_vacuum=FULL; PRAGMA max_page_count=16384;
        CREATE TABLE IF NOT EXISTS tiles(
            tile TEXT PRIMARY KEY, png BLOB NOT NULL, expires INTEGER NOT NULL,
            stale_until INTEGER NOT NULL, etag TEXT, modified TEXT, used INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS tiles_used ON tiles(used, tile);",
    )?;
    Ok(db)
}

#[derive(Default)]
struct Freshness {
    expires: i64,
    stale_until: i64,
    etag: Option<String>,
    modified: Option<String>,
    no_store: bool,
}

struct Tile {
    png: Vec<u8>,
    freshness: Freshness,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn read_tile(path: PathBuf, key: String, time: i64) -> rusqlite::Result<Option<Tile>> {
    let db = cache(path)?;
    let tile = db
        .query_row(
            "SELECT png,expires,stale_until,etag,modified FROM tiles WHERE tile=?1",
            [&key],
            |r| {
                Ok(Tile {
                    png: r.get(0)?,
                    freshness: Freshness {
                        expires: r.get(1)?,
                        stale_until: r.get(2)?,
                        etag: r.get(3)?,
                        modified: r.get(4)?,
                        no_store: false,
                    },
                })
            },
        )
        .optional()?;
    if tile.is_some() {
        db.execute(
            "UPDATE tiles SET used=?1 WHERE tile=?2 AND used<?1",
            params![time, key],
        )?;
    }
    Ok(tile)
}

fn write_tile(path: PathBuf, key: String, tile: Tile, time: i64) -> rusqlite::Result<()> {
    let mut db = cache(path)?;
    if tile.freshness.no_store {
        db.execute("DELETE FROM tiles WHERE tile=?1", [key])?;
        return Ok(());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let available: i64 = tx.query_row(
        "SELECT ?1 - COALESCE(sum(length(png)+128),0) FROM tiles WHERE tile<>?2",
        params![CACHE_LIMIT, key],
        |r| r.get(0),
    )?;
    let excess = (tile.png.len() as i64 + 128 - available).max(0);
    if excess > 0 {
        tx.execute(
            "DELETE FROM tiles WHERE tile IN (
                SELECT tile FROM (SELECT tile, sum(length(png)+128)
                  OVER (ORDER BY used,tile ROWS UNBOUNDED PRECEDING) - length(png)-128 AS prior
                  FROM tiles WHERE tile<>?1) WHERE prior<?2)",
            params![key, excess],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO tiles VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            key,
            tile.png,
            tile.freshness.expires,
            tile.freshness.stale_until,
            tile.freshness.etag,
            tile.freshness.modified,
            time
        ],
    )?;
    tx.commit()
}

#[tauri::command]
pub async fn places_clear_tiles(state: State<'_, AppState>) -> Result<(), String> {
    let path = cache_path(&state);
    blocking(move || {
        if path.is_file() {
            cache(path)
                .and_then(|db| db.execute("DELETE FROM tiles", []))
                .map_err(error)?;
        }
        Ok(())
    })
    .await
}

fn freshness(headers: &HeaderMap, time: i64, old: Option<&Freshness>) -> Freshness {
    let value = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let date = |name| {
        value(name).and_then(|v| {
            chrono::NaiveDateTime::parse_from_str(v, "%a, %d %b %Y %H:%M:%S GMT")
                .ok()
                .map(|value| value.and_utc().timestamp())
        })
    };
    let directives: Vec<_> = headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    let flag = |name: &str| directives.iter().any(|v| v.eq_ignore_ascii_case(name));
    let duration = |name: &str| {
        directives.iter().find_map(|v| {
            let (key, seconds) = v.split_once('=')?;
            key.eq_ignore_ascii_case(name)
                .then(|| seconds.trim_matches('"').parse::<u32>().ok())
                .flatten()
                .map(i64::from)
        })
    };
    let age = value(header::AGE)
        .and_then(|v| v.parse::<u32>().ok())
        .map_or(0, i64::from);
    let origin_time = date(header::DATE).unwrap_or(time);
    let elapsed = age.max(time.saturating_sub(origin_time));
    let seconds = duration("max-age")
        .or_else(|| date(header::EXPIRES).map(|d| d - origin_time))
        .unwrap_or(WEEK);
    let expires = if flag("no-cache") {
        time
    } else {
        time.saturating_add(seconds.saturating_sub(elapsed))
    };
    let stale_until = if flag("must-revalidate") || flag("no-cache") {
        expires
    } else {
        expires.saturating_add(duration("stale-if-error").unwrap_or(0))
    };
    Freshness {
        expires,
        stale_until,
        no_store: flag("no-store"),
        etag: value(header::ETAG)
            .map(str::to_owned)
            .or_else(|| old.and_then(|m| m.etag.clone())),
        modified: value(header::LAST_MODIFIED)
            .map(str::to_owned)
            .or_else(|| old.and_then(|m| m.modified.clone())),
    }
}

async fn fetch_tile(key: &str, old: Option<&Tile>) -> Result<Tile, String> {
    let mut request = CLIENT
        .as_ref()
        .map_err(error)?
        .get(format!("https://tile.openstreetmap.org/{key}.png"));
    if let Some(tile) = old {
        if let Some(etag) = &tile.freshness.etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        if let Some(modified) = &tile.freshness.modified {
            request = request.header(header::IF_MODIFIED_SINCE, modified);
        }
    }
    let mut response = request.send().await.map_err(error)?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        let tile = old.ok_or("В кэше нет исходного тайла")?;
        return Ok(Tile {
            freshness: freshness(response.headers(), now(), Some(&tile.freshness)),
            png: tile.png.clone(),
        });
    }
    if !response.status().is_success() {
        return Err(format!(
            "Подложка временно недоступна ({})",
            response.status()
        ));
    }
    let freshness = freshness(response.headers(), now(), None);
    let mut png = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        if png.len() + chunk.len() > TILE_LIMIT {
            return Err("Слишком большой тайл карты".into());
        }
        png.extend_from_slice(&chunk);
    }
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Подложка вернула непригодный тайл".into());
    }
    Ok(Tile { png, freshness })
}

#[tauri::command]
pub async fn places_tile(
    state: State<'_, AppState>,
    z: u32,
    x: u32,
    y: u32,
) -> Result<Response, String> {
    if !(6..=19).contains(&z) || x >= 1 << z || y >= 1 << z {
        return Err("Некорректный тайл карты".into());
    }
    let key = format!("{z}/{x}/{y}");
    let path = cache_path(&state);
    let time = now();
    let lookup = (path.clone(), key.clone());
    let old = blocking(move || read_tile(lookup.0, lookup.1, time).map_err(error))
        .await
        .unwrap_or_default();
    if let Some(tile) = old.as_ref().filter(|t| t.freshness.expires > time) {
        return Ok(Response::new(tile.png.clone()));
    }
    match fetch_tile(&key, old.as_ref()).await {
        Ok(tile) => {
            let bytes = tile.png.clone();
            let _ = blocking(move || write_tile(path, key, tile, time).map_err(error)).await;
            Ok(Response::new(bytes))
        }
        Err(err) => old
            .filter(|tile| tile.freshness.stale_until > now())
            .map(|tile| Response::new(tile.png))
            .ok_or(err),
    }
}
