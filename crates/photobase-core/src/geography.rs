//! Offline reverse lookup. Coordinates never leave this process.
use crate::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::PathBuf;

pub fn dictionary() -> PathBuf {
    let local = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("places/geonames.sqlite")));
    local.filter(|p| p.is_file()).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/places/geonames.sqlite")
    })
}
pub fn open() -> Result<Connection> {
    Ok(Connection::open_with_flags(
        dictionary(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}
#[derive(Debug)]
pub struct Place {
    pub id: i64,
    pub name: String,
    pub distance: f64,
}

#[derive(serde::Serialize)]
pub struct City {
    name: String,
    country: String,
    latitude: f64,
    longitude: f64,
}

pub fn search(text: &str) -> Result<Vec<City>> {
    let text: String = text.trim().to_lowercase().chars().take(100).collect();
    if text.chars().count() < 2 {
        return Ok(Vec::new());
    }
    let db = open()?;
    let mut statement = db.prepare(
        "SELECT name,country,lat,lon FROM cities WHERE instr(search,?1)>0
         ORDER BY CASE WHEN lower(name)=?1 OR instr(search,?1||' ')=1 AND instr(?1,' ')=0
                       THEN 0 WHEN instr(search,' '||?1||' ')>0 THEN 1 ELSE 2 END,
                  instr(search,?1),length(name),id
         LIMIT 12",
    )?;
    let rows = statement.query_map([text], |r| Ok(City {
        name: r.get(0)?,
        country: r.get(1)?,
        latitude: r.get(2)?,
        longitude: r.get(3)?,
    }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn nearest(db: &Connection, lat: f64, lon: f64) -> Result<Option<Place>> {
    if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90. || lon.abs() > 180. {
        return Ok(None);
    }
    // Split longitude across the date line; expand towards the poles.
    let radius = (100.0_f64 / 6371.0).to_degrees();
    let delta = if lat.abs() + radius >= 90.0 {
        180.0
    } else {
        (radius.to_radians().sin() / lat.to_radians().cos())
            .clamp(-1.0, 1.0)
            .asin()
            .to_degrees()
    };
    let mut stmt=db.prepare("SELECT c.id,c.name,c.country,c.lat,c.lon FROM spatial s JOIN cities c ON c.id=s.id WHERE s.min_lat<=?1+1 AND s.max_lat>=?1-1 AND ((s.min_lon<=?2+?3 AND s.max_lon>=?2-?3) OR (s.min_lon<=?2+?3-360) OR (s.max_lon>=?2-?3+360))")?;
    let rows = stmt.query_map(rusqlite::params![lat, lon, delta], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, f64>(3)?,
            r.get::<_, f64>(4)?,
        ))
    })?;
    let mut best: Option<Place> = None;
    for row in rows {
        let (id, name, country, y, x) = row?;
        let a = ((y - lat).to_radians() / 2.).sin().powi(2)
            + lat.to_radians().cos()
                * y.to_radians().cos()
                * ((x - lon).to_radians() / 2.).sin().powi(2);
        let distance = 12742. * a.clamp(0., 1.).sqrt().asin();
        if distance <= 100.
            && best
                .as_ref()
                .is_none_or(|p| distance < p.distance || (distance == p.distance && id < p.id))
        {
            best = Some(Place {
                id,
                name: format!("{name}, {country}"),
                distance,
            });
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rtree_candidates_cross_date_line_and_include_polar_cap() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE cities(id INTEGER PRIMARY KEY,name TEXT,country TEXT,lat REAL,lon REAL);CREATE VIRTUAL TABLE spatial USING rtree(id,min_lat,max_lat,min_lon,max_lon);INSERT INTO cities VALUES(1,'Date line','ZZ',0,179.95),(2,'Polar','ZZ',89.8,180);INSERT INTO spatial VALUES(1,0,0,179.95,179.95),(2,89.8,89.8,180,180);").unwrap();
        let date_line = nearest(&db, 0., -179.95).unwrap().unwrap();
        assert_eq!(date_line.id, 1);
        assert!(date_line.distance < 12.);
        let pole = nearest(&db, 89.6, 0.).unwrap().unwrap();
        assert_eq!(pole.id, 2);
        assert!(pole.distance < 70.);
        assert!(nearest(&db, 0., 0.).unwrap().is_none());
    }
}
