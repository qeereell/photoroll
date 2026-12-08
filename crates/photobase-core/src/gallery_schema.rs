use crate::{geography, Result};
use rusqlite::Connection;

// The EXIF wall-clock date is intentional: no timezone is invented for EXIF
// without OffsetTimeOriginal. Grouping, periods and ordering share these keys.
pub fn migrate(db: &Connection) -> Result<()> {
    let geo = geography::open()?;
    db.execute_batch("BEGIN IMMEDIATE;
    CREATE TABLE photo_gallery(photo_id INTEGER PRIMARY KEY REFERENCES photos(id),capture_day TEXT,capture_sort TEXT NOT NULL DEFAULT '',camera TEXT NOT NULL DEFAULT '',place_id INTEGER,place_name TEXT,place_distance_km REAL);
    INSERT INTO photo_gallery(photo_id) SELECT id FROM photos;
    CREATE INDEX gallery_new ON photo_gallery((capture_day IS NULL),capture_sort DESC,photo_id DESC);
    CREATE INDEX gallery_old ON photo_gallery((capture_day IS NULL),capture_sort,photo_id);
    CREATE INDEX gallery_day ON photo_gallery(capture_day,photo_id);
    CREATE INDEX gallery_camera ON photo_gallery(camera,photo_id);
    CREATE INDEX gallery_place ON photo_gallery(place_id,photo_id);
    CREATE TRIGGER gallery_photo_insert AFTER INSERT ON photos BEGIN INSERT INTO photo_gallery(photo_id) VALUES(new.id); END;
    CREATE TRIGGER gallery_photo_change AFTER UPDATE OF content_revision ON photos WHEN new.content_revision<>old.content_revision BEGIN UPDATE photo_gallery SET capture_day=NULL,capture_sort='',camera='',place_id=NULL,place_name=NULL,place_distance_km=NULL WHERE photo_id=new.id; END;
    CREATE TRIGGER gallery_details_delete AFTER DELETE ON photo_details BEGIN UPDATE photo_gallery SET capture_day=NULL,capture_sort='',camera='',place_id=NULL,place_name=NULL,place_distance_km=NULL WHERE photo_id=old.photo_id; END;
    ")?;
    // Pure SQL triggers also cover metadata written by any future local worker.
    let values="capture_day=CASE WHEN length(new.taken_at)=19 AND substr(new.taken_at,1,10) GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]' AND substr(new.taken_at,11,1) IN ('T',' ') AND substr(new.taken_at,12,8) GLOB '[0-9][0-9]:[0-9][0-9]:[0-9][0-9]' AND substr(new.taken_at,1,10)=date(substr(new.taken_at,1,10),'+0 days') AND substr(new.taken_at,1,4) BETWEEN '0001' AND '9999' AND substr(new.taken_at,12,2) BETWEEN '00' AND '23' AND substr(new.taken_at,15,2) BETWEEN '00' AND '59' AND substr(new.taken_at,18,2) BETWEEN '00' AND '59' THEN substr(new.taken_at,1,10) END,
    camera=CASE WHEN trim(coalesce(new.model,''))='' THEN trim(coalesce(new.make,'')) WHEN trim(coalesce(new.make,''))='' OR lower(trim(new.model)) LIKE lower(trim(new.make))||'%' THEN trim(new.model) ELSE trim(new.make)||' '||trim(new.model) END,
    place_id=NULL,place_name=NULL,place_distance_km=NULL";
    db.execute_batch(&format!("
      CREATE TRIGGER gallery_details_insert AFTER INSERT ON photo_details WHEN new.content_revision=(SELECT content_revision FROM photos WHERE id=new.photo_id) BEGIN UPDATE photo_gallery SET {values} WHERE photo_id=new.photo_id; UPDATE photo_gallery SET capture_sort=CASE WHEN capture_day IS NULL THEN '' ELSE capture_day||'T'||substr(new.taken_at,12,8) END WHERE photo_id=new.photo_id; END;
      CREATE TRIGGER gallery_details_update AFTER UPDATE ON photo_details WHEN new.content_revision=(SELECT content_revision FROM photos WHERE id=new.photo_id) BEGIN UPDATE photo_gallery SET {values} WHERE photo_id=new.photo_id; UPDATE photo_gallery SET capture_sort=CASE WHEN capture_day IS NULL THEN '' ELSE capture_day||'T'||substr(new.taken_at,12,8) END WHERE photo_id=new.photo_id; END;
      UPDATE photo_details SET taken_at=taken_at;
      "))?;
    backfill_places(db, &geo)?;
    db.execute_batch("PRAGMA user_version=3;COMMIT;")?;
    Ok(())
}

fn backfill_places(db: &Connection, geo: &Connection) -> Result<()> {
    let mut statement=db.prepare("SELECT d.photo_id,d.latitude,d.longitude FROM photo_details d JOIN photos p ON p.id=d.photo_id AND p.content_revision=d.content_revision WHERE d.latitude IS NOT NULL AND d.longitude IS NOT NULL")?;
    let rows = statement.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, f64>(1)?,
            r.get::<_, f64>(2)?,
        ))
    })?;
    for row in rows {
        let (id, lat, lon) = row?;
        if let Some(place) = geography::nearest(geo, lat, lon)? {
            db.execute("UPDATE photo_gallery SET place_id=?2,place_name=?3,place_distance_km=?4 WHERE photo_id=?1",rusqlite::params![id,place.id,place.name,place.distance])?;
        }
    }
    Ok(())
}
