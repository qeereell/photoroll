use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Accent {
    version: u8,
    mode: String,
    colors: [String; 2],
    angle: u16,
}

pub fn validate_accent(value: &str) -> Result<(), String> {
    let invalid =
        || "Некорректный акцент: нужны режим, два HEX-цвета и угол от 0 до 360°".to_string();
    if value.len() > 256 {
        return Err(invalid());
    }
    let a: Accent = serde_json::from_str(value).map_err(|_| invalid())?;
    if a.version != 1
        || !matches!(a.mode.as_str(), "default" | "solid" | "gradient")
        || a.angle > 360
        || a.colors.iter().any(|c| {
            c.len() != 7
                || !c.starts_with('#')
                || !c.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        })
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_free_palette_and_rejects_malformed_payloads() {
        for mode in ["default", "solid", "gradient"] {
            assert!(validate_accent(&format!(
                r##"{{"version":1,"mode":"{mode}","colors":["#FFFFFF","#000000"],"angle":360}}"##
            ))
            .is_ok());
        }
        for payload in [
            r##"{"version":1,"mode":"gradient","colors":["#fff","#000000"],"angle":90}"##,
            r##"{"version":1,"mode":"gradient","colors":["#ffffff","#000000"],"angle":361}"##,
            r##"{"version":1,"mode":"solid","colors":["red","#000000"],"angle":0}"##,
            r##"{"version":1,"mode":"solid","colors":["#ffffff","#000000"],"angle":0,"extra":true}"##,
            "null",
            "{}",
        ] {
            assert!(validate_accent(payload).is_err(), "{payload}");
        }
    }
}
