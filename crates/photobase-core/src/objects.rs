use crate::Result;
use rusqlite::Connection;

// Increment when weights, preprocessing, thresholds or label meanings change.
pub const PIPELINE: i64 = 1;

pub(crate) fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS photo_objects(
            photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL,
            pipeline INTEGER NOT NULL,
            labels INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

pub(crate) fn search_mask(query: &str) -> Option<i64> {
    query
        .to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .try_fold(0, |mask, word| {
            let bit = match word {
                "собака" | "собаки" | "собаку" | "собаке" | "собакой" | "собак"
                | "собакам" | "собаками" | "собаках" | "пес" | "пса" | "псы"
                | "щенок" | "щенки" | "щенка" | "щенков" => 1,
                "кошка" | "кошки" | "кошку" | "кошке" | "кошкой" | "кошек" | "кошкам"
                | "кошками" | "кошках" | "кот" | "кота" | "коту" | "котом" | "коте"
                | "коты" | "котов" | "котенок" | "котята" | "котенка" | "котят" => 2,
                "дерево" | "дерева" | "дереву" | "деревом" | "дереве" | "деревья"
                | "деревьев" | "деревьям" | "деревьями" | "деревьях" => 4,
                "небо" | "неба" | "небу" | "небе" | "небом" | "небеса" | "небес" => 8,
                _ => return None,
            };
            Some(mask | bit)
        })
        .filter(|mask| *mask != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_whole_supported_words() {
        assert_eq!(search_mask("КОТОВ, пёс"), Some(3));
        assert_eq!(search_mask("деревья небо"), Some(12));
        assert_eq!(search_mask("небоскрёб"), None);
        assert_eq!(search_mask("кошка123"), None);
        assert_eq!(search_mask("фото собаки.jpg"), None);
        assert_eq!(search_mask("..."), None);
    }
}
