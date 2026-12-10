//! Separate local analysis database. Revisions and pipeline keys invalidate stale results.
use crate::{Analysis, AnalyzedFace, Face};
use photobase_core::{catalog::PhotoItem, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::{path::Path, time::Duration};

pub struct FaceStore {
    database: Connection,
}

fn validate(analysis: &Analysis) -> Result<()> {
    if analysis.width == 0
        || analysis.height == 0
        || analysis.faces.len() > 100
        || !analysis.detection_ms.is_finite()
        || !analysis.recognition_ms.is_finite()
    {
        return Err("Invalid face analysis".into());
    }
    for item in &analysis.faces {
        let face = &item.face;
        if face
            .bounds
            .iter()
            .chain(face.landmarks.iter().flatten())
            .any(|v| !v.is_finite())
            || face.bounds[2] <= 0.0
            || face.bounds[3] <= 0.0
            || !face.detector_score.is_finite()
        {
            return Err("Invalid face geometry".into());
        }
        if let Some(embedding) = &item.embedding {
            if embedding.len() != 128 || embedding.iter().any(|v| !v.is_finite()) {
                return Err("Invalid stored face embedding".into());
            }
            let squared_norm: f32 = embedding.iter().map(|v| v * v).sum();
            if (squared_norm - 1.0).abs() > 0.001 {
                return Err("Stored embedding is not normalized".into());
            }
        }
    }
    Ok(())
}

impl FaceStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let database = Connection::open(path)?;
        database.busy_timeout(Duration::from_secs(3))?;
        database.pragma_update(None, "journal_mode", "WAL")?;
        database.pragma_update(None, "synchronous", "NORMAL")?;
        database.pragma_update(None, "foreign_keys", "ON")?;
        let version: u32 = database.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > 3 {
            return Err("Unsupported face database version".into());
        }
        if version == 0 {
            database.execute_batch("BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS face_analyses (
                path TEXT PRIMARY KEY, content_revision INTEGER NOT NULL, size_bytes INTEGER NOT NULL,
                modified_ns TEXT NOT NULL, pipeline_key TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL,
                detection_ms REAL NOT NULL, recognition_ms REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS face_vectors (
                path TEXT NOT NULL REFERENCES face_analyses(path) ON DELETE CASCADE,
                ordinal INTEGER NOT NULL, geometry TEXT NOT NULL, embedding BLOB, review_reason TEXT,
                PRIMARY KEY(path,ordinal)
            );
            COMMIT;")?;
        }
        crate::people::initialize(&database)?;
        Ok(Self { database })
    }

    pub fn count_faces(&self, photo: &PhotoItem, pipeline: &str) -> Result<Option<usize>> {
        let path = photo.path.to_string_lossy();
        let exists: Option<i64> = self.database.query_row(
            "SELECT 1 FROM face_analyses WHERE path=?1 AND content_revision=?2 AND size_bytes=?3 AND modified_ns=?4 AND pipeline_key=?5",
            params![path, photo.content_revision, i64::try_from(photo.size_bytes)?, photo.modified_ns, pipeline],
            |row| row.get(0),
        ).optional()?;
        if exists.is_none() {
            return Ok(None);
        }
        let count: i64 = self.database.query_row(
            "SELECT COUNT(*) FROM face_vectors WHERE path=?1",
            [path],
            |row| row.get(0),
        )?;
        Ok(Some(count as usize))
    }

    pub fn load(&self, photo: &PhotoItem, pipeline: &str) -> Result<Option<Analysis>> {
        let path = photo.path.to_string_lossy();
        let Some(mut analysis) = self.database.query_row(
            "SELECT width,height,detection_ms,recognition_ms FROM face_analyses
             WHERE path=?1 AND content_revision=?2 AND size_bytes=?3 AND modified_ns=?4 AND pipeline_key=?5",
            params![path, photo.content_revision, i64::try_from(photo.size_bytes)?, photo.modified_ns, pipeline],
            |row| Ok(Analysis { width: row.get(0)?, height: row.get(1)?, detection_ms: row.get(2)?, recognition_ms: row.get(3)?, faces: Vec::new() }),
        ).optional()? else { return Ok(None); };
        let mut statement = self.database.prepare("SELECT geometry,embedding,review_reason FROM face_vectors WHERE path=?1 ORDER BY ordinal LIMIT 101")?;
        let rows = statement.query_map([path], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<Vec<u8>>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (geometry, bytes, review_reason) = row?;
            let face: Face = serde_json::from_str(&geometry)?;
            let embedding = match bytes {
                Some(bytes) if bytes.len() == 512 => Some(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|v| f32::from_le_bytes(*v))
                        .collect(),
                ),
                Some(_) => return Err("Invalid embedding blob length".into()),
                None => None,
            };
            analysis.faces.push(AnalyzedFace {
                face,
                embedding,
                review_reason,
            });
        }
        validate(&analysis)?;
        Ok(Some(analysis))
    }

    pub fn save(&mut self, photo: &PhotoItem, pipeline: &str, analysis: &Analysis) -> Result<()> {
        self.save_inner(photo, pipeline, analysis, false)
    }

    /// Hold the catalog write reservation through the revision check and face commit.
    /// This prevents a concurrent scan from changing the indexed revision in between.
    pub fn save_current(
        &mut self,
        catalog: &Path,
        photo: &PhotoItem,
        pipeline: &str,
        analysis: &Analysis,
    ) -> Result<()> {
        self.database.execute(
            "ATTACH DATABASE ?1 AS catalog",
            [catalog.to_string_lossy().as_ref()],
        )?;
        let result = self.save_inner(photo, pipeline, analysis, true);
        let detach = self.database.execute_batch("DETACH DATABASE catalog");
        result?;
        detach?;
        Ok(())
    }

    fn save_inner(
        &mut self,
        photo: &PhotoItem,
        pipeline: &str,
        analysis: &Analysis,
        check_catalog: bool,
    ) -> Result<()> {
        validate(analysis)?;
        let transaction = self
            .database
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let path = photo.path.to_string_lossy();
        if check_catalog {
            let valid: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM catalog.photos p WHERE p.id=?1 AND p.path=?2 AND p.content_revision=?3 AND p.size_bytes=?4 AND p.modified_ns=?5 AND EXISTS(SELECT 1 FROM catalog.root_files r WHERE r.photo_id=p.id AND r.available=1))", params![photo.id,path,photo.content_revision,i64::try_from(photo.size_bytes)?,photo.modified_ns], |r| r.get(0))?;
            if !valid {
                return Err("Catalog revision changed during face analysis".into());
            }
        }
        transaction.execute("DELETE FROM face_analyses WHERE path=?1", [&path])?;
        transaction.execute(
            "INSERT INTO face_analyses VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                path,
                photo.content_revision,
                i64::try_from(photo.size_bytes)?,
                photo.modified_ns,
                pipeline,
                analysis.width,
                analysis.height,
                analysis.detection_ms,
                analysis.recognition_ms
            ],
        )?;
        for (ordinal, item) in analysis.faces.iter().enumerate() {
            let embedding = item.embedding.as_ref().map(|values| {
                values
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect::<Vec<_>>()
            });
            transaction.execute(
                "INSERT INTO face_vectors VALUES (?1,?2,?3,?4,?5)",
                params![
                    path,
                    ordinal as u32,
                    serde_json::to_string(&item.face)?,
                    embedding,
                    item.review_reason
                ],
            )?;
        }
        crate::people::sync(&transaction, &path)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn photo() -> PhotoItem {
        PhotoItem {
            source_stamp: None,
            stack: None,
            portrait_other_id: None,
            capture_day: None,
            id: 1,
            path: PathBuf::from("C:/photos/лицо.jpg"),
            size_bytes: 100,
            modified_ns: "123".to_owned(),
            content_revision: 1,
            favorite: false,
            details: None,
        }
    }
    fn analysis() -> Analysis {
        Analysis {
            width: 640,
            height: 480,
            detection_ms: 1.0,
            recognition_ms: 2.0,
            faces: vec![AnalyzedFace {
                face: Face {
                    bounds: [10.0, 20.0, 100.0, 100.0],
                    landmarks: crate::TEMPLATE,
                    detector_score: 0.99,
                },
                embedding: Some(crate::normalize(&[1.0; 128]).unwrap()),
                review_reason: None,
            }],
        }
    }

    #[test]
    fn roundtrip_invalidation_empty_results_and_failed_write_preserve_data() {
        let path = std::env::temp_dir().join(format!(
            "photobase-faces-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut store = FaceStore::open(&path).unwrap();
        let mut photo = photo();
        let mut value = analysis();
        store.save(&photo, "v1", &value).unwrap();
        drop(store);
        let mut store = FaceStore::open(&path).unwrap();
        let cached = store.load(&photo, "v1").unwrap().unwrap();
        assert_eq!(cached.faces[0].embedding, value.faces[0].embedding);
        assert!(store.load(&photo, "v2").unwrap().is_none());
        photo.content_revision += 1;
        assert!(store.load(&photo, "v1").unwrap().is_none());
        photo.content_revision -= 1;
        photo.modified_ns = "999".to_owned();
        assert!(store.load(&photo, "v1").unwrap().is_none());
        photo.modified_ns = "123".to_owned();
        photo.size_bytes += 1;
        assert!(store.load(&photo, "v1").unwrap().is_none());
        photo.size_bytes -= 1;
        value.faces[0].embedding = Some(vec![f32::NAN; 128]);
        assert!(store.save(&photo, "v1", &value).is_err());
        assert_eq!(store.load(&photo, "v1").unwrap().unwrap().faces.len(), 1);
        value.faces.clear();
        store.save(&photo, "v1", &value).unwrap();
        assert!(store.load(&photo, "v1").unwrap().unwrap().faces.is_empty());
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
}
