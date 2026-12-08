use super::{filtered, open, photo_page, GalleryQuery, PhotoPage, FILTER_JOINS};
use crate::Result;
use rusqlite::{params_from_iter, Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const VALID: &str = "latitude BETWEEN -90 AND 90 AND longitude BETWEEN -180 AND 180";

pub(crate) fn migrate(db: &Connection) -> Result<()> {
    let migrated = |db: &Connection| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='photo_gps_revision')",
            [],
            |r| r.get::<_, bool>(0),
        )
    };
    if migrated(db)? {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    if !migrated(&tx)? {
        let add_details = format!("INSERT OR REPLACE INTO photo_gps
            SELECT d.photo_id,d.latitude,d.latitude,d.longitude,d.longitude
            FROM photo_details d JOIN photos p ON p.id=d.photo_id AND p.content_revision=d.content_revision
            WHERE {VALID}");
        let add_one = format!("{add_details} AND d.photo_id=new.photo_id;");
        tx.execute_batch(&format!(
            "CREATE VIRTUAL TABLE photo_gps USING rtree(id,min_lat,max_lat,min_lon,max_lon);
             {add_details};
             CREATE TRIGGER photo_gps_insert AFTER INSERT ON photo_details BEGIN {add_one} END;
             CREATE TRIGGER photo_gps_update AFTER UPDATE OF photo_id, content_revision, latitude, longitude ON photo_details
               BEGIN DELETE FROM photo_gps WHERE id=old.photo_id; {add_one} END;
             CREATE TRIGGER photo_gps_delete AFTER DELETE ON photo_details
               BEGIN DELETE FROM photo_gps WHERE id=old.photo_id; END;
             CREATE TRIGGER photo_gps_revision AFTER UPDATE OF content_revision ON photos
               WHEN new.content_revision<>old.content_revision
               BEGIN DELETE FROM photo_gps WHERE id=old.id; {add_details} AND d.photo_id=new.id; END;
             CREATE TRIGGER photo_gps_photo_delete AFTER DELETE ON photos
               BEGIN DELETE FROM photo_gps WHERE id=old.id; END;"
        ))?;
    }
    tx.commit()?;
    Ok(())
}

/// Longitude is unwrapped, so 175° to 185° crosses the date line.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Bounds {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

const WORLD: Bounds = Bounds {
    south: -90.,
    west: -180.,
    north: 90.,
    east: 180.,
};

impl Bounds {
    pub(super) fn validate(self) -> Result<()> {
        if !(-90. ..=90.).contains(&self.south)
            || !(-90. ..=90.).contains(&self.north)
            || self.north < self.south
            || !(-720. ..=720.).contains(&self.west)
            || !(-720. ..=720.).contains(&self.east)
            || self.east < self.west
        {
            return Err("Некорректные границы карты".into());
        }
        Ok(())
    }

    fn longitude_intervals(self) -> Vec<(f64, f64)> {
        let width = self.east - self.west;
        if width >= 360. {
            return vec![(-180., 180.)];
        }
        let west = (self.west + 180.).rem_euclid(360.) - 180.;
        let east = west + width;
        if east >= 180. {
            vec![(west, 180.), (-180., east - 360.)]
        } else if west == -180. {
            vec![(west, east), (180., 180.)]
        } else {
            vec![(west, east)]
        }
    }
}

pub(super) fn source(bounds: Bounds) -> String {
    let Bounds { south, north, .. } = bounds;
    let intervals = bounds.longitude_intervals();
    let scans: Vec<_> = intervals
        .iter()
        .map(|(west, east)| {
            format!(
                "SELECT s.id FROM photo_gps s WHERE s.min_lat<={north} AND s.max_lat>={south}
         AND s.min_lon<={east} AND s.max_lon>={west}"
            )
        })
        .collect();
    let longitude: Vec<_> = intervals
        .iter()
        .map(|(west, east)| format!("gps.longitude BETWEEN {west} AND {east}"))
        .collect();
    // Visit catalog rows in ID order after the R-Tree search. A world view
    // otherwise jumps between SQLite pages in geographic order for each join.
    // The exact coordinates reject edge hits from outward R-Tree rounding.
    format!(
        "(SELECT candidates.id,gps.latitude,gps.longitude
          FROM ({} ORDER BY id LIMIT -1) candidates
          CROSS JOIN photo_details gps ON gps.photo_id=candidates.id
          WHERE gps.latitude BETWEEN {south} AND {north} AND ({}))
         spatial CROSS JOIN photos p ON p.id=spatial.id
         CROSS JOIN photo_gallery g ON g.photo_id=p.id {FILTER_JOINS}",
        scans.join(" UNION "),
        longitude.join(" OR ")
    )
}

#[derive(Serialize)]
pub struct Marker {
    id: i64,
    revision: i64,
    latitude: f64,
    longitude: f64,
    count: u64,
    bounds: Bounds,
}

#[derive(Serialize)]
pub struct Viewport {
    markers: Vec<Marker>,
    page: PhotoPage,
}

fn points(query: &GalleryQuery, condition: &str) -> String {
    format!(
        "SELECT p.id,p.content_revision,spatial.latitude,spatial.longitude FROM {} {condition}",
        source(query.bounds.unwrap_or(WORLD))
    )
}

fn mercator(latitude: f64) -> f64 {
    latitude
        .clamp(-85.05112878, 85.05112878)
        .to_radians()
        .tan()
        .asinh()
}

pub fn viewport(
    database: &Path,
    mut query: GalleryQuery,
    columns: u32,
    rows: u32,
) -> Result<Viewport> {
    let bounds = query.bounds.ok_or("Не заданы границы карты")?;
    bounds.validate()?;
    query.collapse_portraits = false;
    query.group_similar = false;
    query.offset = 0;
    let mut connection = open(database)?;
    let (condition, args) = filtered(&connection, database, &query)?;
    let tx = connection.transaction()?;
    let mut markers = BTreeMap::<(u32, u32), Marker>::new();
    let mut total = 0;
    let south = mercator(bounds.south);
    let height = (mercator(bounds.north) - south).max(f64::EPSILON);
    let full = bounds.east - bounds.west >= 360.;
    let west = bounds.west;
    let width = if full {
        360.
    } else {
        (bounds.east - west).max(f64::EPSILON)
    };
    {
        let mut stmt = tx.prepare(&points(&query, &condition))?;
        let mut result = stmt.query(params_from_iter(args.iter()))?;
        while let Some(row) = result.next()? {
            let id: i64 = row.get(0)?;
            let revision = row.get(1)?;
            let latitude: f64 = row.get(2)?;
            let raw_lon: f64 = row.get(3)?;
            let longitude = west + (raw_lon - west).rem_euclid(360.);
            let x = cell((longitude - west) / width, columns.clamp(1, 24));
            let y = cell((mercator(latitude) - south) / height, rows.clamp(1, 16));
            let marker = markers.entry((x, y)).or_insert(Marker {
                id,
                revision,
                latitude,
                longitude,
                count: 0,
                bounds: Bounds {
                    south: latitude,
                    north: latitude,
                    west: longitude,
                    east: longitude,
                },
            });
            marker.count += 1;
            marker.bounds.south = marker.bounds.south.min(latitude);
            marker.bounds.north = marker.bounds.north.max(latitude);
            marker.bounds.west = marker.bounds.west.min(longitude);
            marker.bounds.east = marker.bounds.east.max(longitude);
            if id > marker.id {
                marker.id = id;
                marker.revision = revision;
                marker.latitude = latitude;
                marker.longitude = longitude;
            }
            total += 1;
        }
    }
    let page = photo_page(&tx, &query, &condition, args, Some(total))?;
    Ok(Viewport {
        markers: markers.into_values().collect(),
        page,
    })
}

fn cell(fraction: f64, count: u32) -> u32 {
    ((fraction * f64::from(count)) as u32).min(count - 1)
}

#[derive(Serialize)]
pub struct OfflineSuggestion {
    name: String,
    count: u64,
    bounds: Bounds,
    cell_x: u32,
    cell_y: u32,
}

/// Group indexed coordinates into compact, stable cells at z11 for regional downloads.
pub fn offline_suggestions(
    database: &Path,
    mut query: GalleryQuery,
    automatic: bool,
) -> Result<Vec<OfflineSuggestion>> {
    if !automatic {
        query.bounds = None;
    } else if let Some(bounds) = query.bounds {
        bounds.validate()?;
    }
    query.collapse_portraits = false;
    query.group_similar = false;
    let db = open(database)?;
    let (condition, args) = filtered(&db, database, &query)?;
    let mut statement = db.prepare(&points(&query, &condition))?;
    let mut rows = statement.query(params_from_iter(args.iter()))?;
    let limit = 85.0511287798;
    let mut cells = BTreeMap::<(u32, u32), OfflineSuggestion>::new();
    while let Some(row) = rows.next()? {
        let lat = row.get::<_, f64>(2)?;
        let lon = row.get::<_, f64>(3)?;
        if lat.abs() > limit { continue; }
        let lon = if lon == 180. { -180. } else { lon };
        let x = cell((lon + 180.) / 360., 2048);
        let y = cell((1. - mercator(lat) / std::f64::consts::PI) / 2., 2048);
        let group = cells.entry((x, y)).or_insert_with(|| OfflineSuggestion {
            name: String::new(),
            count: 0,
            bounds: Bounds { south: lat, north: lat, west: lon, east: lon },
            cell_x: x,
            cell_y: y,
        });
        group.count += 1;
        group.bounds.south = group.bounds.south.min(lat);
        group.bounds.north = group.bounds.north.max(lat);
        group.bounds.west = group.bounds.west.min(lon);
        group.bounds.east = group.bounds.east.max(lon);
    }
    let mut groups: Vec<_> = cells.into_values().collect();
    groups.sort_by_key(|group| std::cmp::Reverse(group.count));
    groups.truncate(24);
    let cities = crate::geography::open().ok();
    for group in &mut groups {
        let lat = (group.bounds.south + group.bounds.north) / 2.;
        let lon = (group.bounds.west + group.bounds.east) / 2.;
        group.name = cities.as_ref().and_then(|db| crate::geography::nearest(db, lat, lon).ok().flatten())
            .filter(|place| place.distance <= 30.)
            .map_or_else(|| format!("{lat:.3}°, {lon:.3}°"), |place| place.name);
        group.bounds.south = (group.bounds.south - 0.035).max(-limit);
        group.bounds.north = (group.bounds.north + 0.035).min(limit);
        group.bounds.west -= 0.055;
        group.bounds.east += 0.055;
    }
    Ok(groups)
}

pub fn extent(database: &Path, mut query: GalleryQuery) -> Result<Option<Bounds>> {
    query.bounds = None;
    query.collapse_portraits = false;
    let db = open(database)?;
    let (condition, args) = filtered(&db, database, &query)?;
    let mut stmt = db.prepare(&points(&query, &condition))?;
    let mut rows = stmt.query(params_from_iter(args.iter()))?;
    let mut south: f64 = 90.;
    let mut north: f64 = -90.;
    let mut longitudes = Vec::new();
    while let Some(row) = rows.next()? {
        let lat = row.get(2)?;
        south = south.min(lat);
        north = north.max(lat);
        longitudes.push(row.get::<_, f64>(3)?);
    }
    longitudes.sort_unstable_by(f64::total_cmp);
    let Some(&first) = longitudes.first() else {
        return Ok(None);
    };
    let mut gap = first + 360. - longitudes.last().unwrap();
    let mut west = first;
    for pair in longitudes.windows(2) {
        if pair[1] - pair[0] > gap {
            gap = pair[1] - pair[0];
            west = pair[1];
        }
    }
    Ok(Some(Bounds {
        south,
        west,
        north,
        east: west + (360. - gap),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn longitude_intervals_include_both_encodings_of_the_date_line() {
        let b = Bounds {
            west: 179.,
            east: 181.,
            ..WORLD
        };
        assert_eq!(b.longitude_intervals(), vec![(179., 180.), (-180., -179.)]);
        let b = Bounds {
            west: 180.,
            east: 181.,
            ..WORLD
        };
        assert_eq!(b.longitude_intervals(), vec![(-180., -179.), (180., 180.)]);
        assert_eq!(WORLD.longitude_intervals(), vec![(-180., 180.)]);
        assert!(Bounds {
            east: f64::NAN,
            ..WORLD
        }
        .validate()
        .is_err());
    }

    #[test]
    #[ignore = "uses the 48,000-row isolated fixture from prepare_places_fixture.py"]
    fn measure_spatial_query() {
        let database =
            Path::new(&std::env::var("PHOTO_ROLL_PLACES_BENCH_DB").unwrap()).to_path_buf();
        let db = open(&database).unwrap();
        let indexed: i64 = db
            .query_row("SELECT count(*) FROM photo_gps", [], |r| r.get(0))
            .unwrap();
        assert!(indexed >= 48_000);
        for (label, bounds) in [
            ("world", WORLD),
            (
                "moscow",
                Bounds {
                    south: 55.68,
                    west: 37.49,
                    north: 55.82,
                    east: 37.75,
                },
            ),
            (
                "street",
                Bounds {
                    south: 55.750,
                    west: 37.616,
                    north: 55.754,
                    east: 37.620,
                },
            ),
            (
                "date-line",
                Bounds {
                    south: -17.6,
                    west: 179.95,
                    north: -17.4,
                    east: 180.01,
                },
            ),
        ] {
            let query = GalleryQuery {
                bounds: Some(bounds),
                limit: 60,
                ..GalleryQuery::default()
            };
            let (condition, args) = filtered(&db, &database, &query).unwrap();
            let sql = points(&query, &condition);
            let mut explain = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan: Vec<String> = explain
                .query_map(params_from_iter(args.iter()), |r| r.get(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(
                plan.iter()
                    .any(|line| line.contains("SCAN s VIRTUAL TABLE INDEX")),
                "{plan:?}"
            );
            let mut stmt = db.prepare(&sql).unwrap();
            let mut sql_times = Vec::new();
            let mut viewport_times = Vec::new();
            let mut count = 0;
            for run in 0..31 {
                let start = Instant::now();
                let mut stream = stmt.query(params_from_iter(args.iter())).unwrap();
                count = 0;
                while stream.next().unwrap().is_some() {
                    count += 1;
                }
                let elapsed = start.elapsed().as_secs_f64() * 1000.;
                let start = Instant::now();
                let result = viewport(&database, query.clone(), 14, 8).unwrap();
                let elapsed_viewport = start.elapsed().as_secs_f64() * 1000.;
                assert_eq!(result.page.total, count);
                assert_eq!(result.markers.iter().map(|m| m.count).sum::<u64>(), count);
                if run > 0 {
                    sql_times.push(elapsed);
                    viewport_times.push(elapsed_viewport);
                }
            }
            sql_times.sort_by(f64::total_cmp);
            viewport_times.sort_by(f64::total_cmp);
            println!("{label}: indexed {indexed} / matched {count}, SQL p50/p95 {:.2}/{:.2} ms, viewport p50/p95 {:.2}/{:.2} ms",
                (sql_times[14]+sql_times[15])/2., sql_times[28],
                (viewport_times[14]+viewport_times[15])/2., viewport_times[28]);
            println!("{plan:?}");
        }
    }
}
