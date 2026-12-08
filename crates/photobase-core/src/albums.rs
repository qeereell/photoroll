//! Manual albums reference catalog photos and never write to original files.
use crate::Result;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::{path::Path, time::Duration};

#[derive(Serialize)]
pub struct Album {
    id: i64,
    name: String,
    cover_id: Option<i64>,
    photo_count: i64,
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS albums(
        id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
        cover_id INTEGER REFERENCES photos(id) ON DELETE SET NULL);
        CREATE TABLE IF NOT EXISTS album_photos(
        album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
        photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
        PRIMARY KEY(album_id,photo_id));",
    )?;
    Ok(db)
}

pub fn list(path: &Path) -> Result<Vec<Album>> {
    let db = open(path)?;
    let mut stmt = db.prepare(
        "SELECT a.id,a.name,COALESCE(a.cover_id,MIN(p.photo_id)),COUNT(p.photo_id)
        FROM albums a LEFT JOIN album_photos p ON p.album_id=a.id
        GROUP BY a.id ORDER BY a.name COLLATE NOCASE,a.id",
    )?;
    let albums = stmt
        .query_map([], |r| {
            Ok(Album {
                id: r.get(0)?,
                name: r.get(1)?,
                cover_id: r.get(2)?,
                photo_count: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(albums)
}

pub fn change(
    path: &Path,
    action: &str,
    id: Option<i64>,
    name: Option<String>,
    ids: &[i64],
) -> Result<i64> {
    let mut db = open(path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let title = name.as_deref().unwrap_or("").trim();
    if matches!(action, "create" | "rename")
        && (title.is_empty() || title.chars().count() > 120 || title.chars().any(char::is_control))
    {
        return Err("Введите название длиной от 1 до 120 символов".into());
    }
    let album = if action == "create" {
        tx.execute("INSERT INTO albums(name) VALUES(?)", [title])?;
        tx.last_insert_rowid()
    } else {
        let id = id.ok_or("Выберите альбом")?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM albums WHERE id=?)",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err("Альбом больше недоступен".into());
        }
        id
    };
    match action {
        "create"|"add"=>{
            let mut available=tx.prepare("SELECT EXISTS(SELECT 1 FROM root_files WHERE photo_id=? AND available=1)")?;
            let mut add=tx.prepare("INSERT OR IGNORE INTO album_photos VALUES(?,?)")?;
            for photo in ids {
                if !available.query_row([photo],|r|r.get::<_,bool>(0))? {return Err("Одна из выбранных фотографий больше недоступна. Проверьте выбор.".into())}
                add.execute(params![album,photo])?;
            }
            if let Some(first)=ids.first(){tx.execute("UPDATE albums SET cover_id=COALESCE(cover_id,?) WHERE id=?",params![first,album])?;}
        }
        "rename"=>{tx.execute("UPDATE albums SET name=? WHERE id=?",params![title,album])?;}
        "cover"=>{
            if ids.len()!=1 || tx.execute("UPDATE albums SET cover_id=?1 WHERE id=?2 AND EXISTS(SELECT 1 FROM album_photos WHERE album_id=?2 AND photo_id=?1)",params![ids[0],album])?!=1{return Err("Выберите один снимок из альбома".into())}
        }
        "exclude"=>{
            let mut remove=tx.prepare("DELETE FROM album_photos WHERE album_id=? AND photo_id=?")?;
            for photo in ids {remove.execute(params![album,photo])?;}
            tx.execute("UPDATE albums SET cover_id=(SELECT MIN(photo_id) FROM album_photos WHERE album_id=?1) WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM album_photos WHERE album_id=?1 AND photo_id=cover_id)",[album])?;
        }
        "delete"=>{tx.execute("DELETE FROM albums WHERE id=?",[album])?;}
        _=>return Err("Неизвестное действие альбома".into())
    }
    tx.commit()?;
    Ok(album)
}
