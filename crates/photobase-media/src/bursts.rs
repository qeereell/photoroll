//! Features are derived from existing oriented <=512 JPEG previews only.
use image::{imageops::FilterType, DynamicImage, ImageReader};
use photobase_core::{catalog, stacks, Result};
use serde::Serialize;
use std::path::Path;

pub fn feature(image: &DynamicImage) -> Option<stacks::Feature> {
    let rgb = image
        .resize_exact(16, 16, FilterType::Triangle)
        .to_rgb8()
        .into_raw();
    let horizontal = image.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let vertical = image.resize_exact(8, 9, FilterType::Triangle).to_luma8();
    // Keep the two directions independent so a match on one axis cannot
    // compensate for changed structure along the other.
    let mut hash = 0u128;
    for y in 0..8 {
        for x in 0..8 {
            if horizontal[(x, y)][0] > horizontal[(x + 1, y)][0].saturating_add(3) {
                hash |= 1 << (y * 8 + x);
            }
            if vertical[(x, y)][0] > vertical[(x, y + 1)][0].saturating_add(3) {
                hash |= 1 << (64 + y * 8 + x);
            }
        }
    }
    let quality_image = image
        .resize_exact(128, 128, FilterType::Triangle)
        .to_luma8();
    let mean = quality_image.pixels().map(|p| f64::from(p[0])).sum::<f64>() / 16384.;
    let variance = quality_image
        .pixels()
        .map(|p| (f64::from(p[0]) - mean).powi(2))
        .sum::<f64>()
        / 16384.;
    // Uniform/very low-information frames cannot establish a shared scene.
    if variance < 80. {
        return None;
    }
    let mut edge = 0.;
    let mut clipped = 0.;
    for y in 1..127 {
        for x in 1..127 {
            let v = f64::from(quality_image[(x, y)][0]);
            edge += (4. * v
                - f64::from(quality_image[(x - 1, y)][0])
                - f64::from(quality_image[(x + 1, y)][0])
                - f64::from(quality_image[(x, y - 1)][0])
                - f64::from(quality_image[(x, y + 1)][0]))
            .powi(2);
            if !(8. ..=247.).contains(&v) {
                clipped += 1.;
            }
        }
    }
    Some(stacks::Feature {
        hash,
        pixels: rgb,
        quality: (edge / 15876.).ln_1p() - 4. * clipped / 15876.,
        aspect: f64::from(image.width()) / f64::from(image.height()),
    })
}

#[derive(Serialize)]
pub struct Batch {
    pub next: i64,
    pub done: bool,
    pub analyzed: u32,
    pub joined: u32,
    pub unavailable: u32,
}
pub fn analyze_one(database: &Path, cache: &Path, id: i64) -> Result<bool> {
    let mut timing = crate::profile::Timer::stack(id);
    let photo = catalog::get_photo(database, id)?;
    if photo.capture_day.is_none() || stacks::has_feature(&stacks::open(database)?, &photo)? {
        return Ok(false);
    }
    let file = cache.join(format!("v2-{id}-{}-512.jpg", photo.content_revision));
    timing.begin("stack_decode");
    let mut reader = ImageReader::open(file)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(8 * 1024 * 1024);
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    reader.limits(limits);
    let image = reader.decode()?;
    timing.begin("stack_feature");
    let feature = feature(&image).unwrap_or(stacks::Feature {
        hash: 0,
        pixels: vec![],
        quality: 0.,
        aspect: 1.,
    });
    timing.begin("stack_record_sql");
    stacks::record(database, &photo, &feature)
}
pub fn batch(database: &Path, cache: &Path, after: i64) -> Result<Batch> {
    let db = stacks::open(database)?;
    let mut stmt=db.prepare("SELECT p.id FROM photos p JOIN photo_gallery g ON g.photo_id=p.id WHERE p.id>?1 AND g.capture_day IS NOT NULL AND EXISTS(SELECT 1 FROM root_files r WHERE r.photo_id=p.id AND r.available=1) AND NOT EXISTS(SELECT 1 FROM burst_features f WHERE f.photo_id=p.id AND f.revision=p.content_revision AND f.pipeline=?2) ORDER BY p.id LIMIT 32")?;
    let ids = stmt
        .query_map([after, stacks::PIPELINE], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut result = Batch {
        next: after,
        done: ids.len() < 32,
        analyzed: 0,
        joined: 0,
        unavailable: 0,
    };
    for id in ids {
        result.next = id;
        let photo = catalog::get_photo(database, id)?;
        let file = cache.join(format!("v2-{id}-{}-512.jpg", photo.content_revision));
        // A failed/missing preview remains a singleton. No original fallback.
        let read = || -> Result<Option<stacks::Feature>> {
            let mut reader = ImageReader::open(&file)?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(8 * 1024 * 1024);
            limits.max_image_width = Some(512);
            limits.max_image_height = Some(512);
            reader.limits(limits);
            Ok(feature(&reader.decode()?))
        };
        match read() {
            Ok(Some(f)) => {
                result.analyzed += 1;
                if stacks::record(database, &photo, &f)? {
                    result.joined += 1;
                }
            }
            _ => result.unavailable += 1,
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vertical_structure_can_reject_a_horizontal_match() {
        let gradient = |striped| {
            let image = image::GrayImage::from_fn(128, 128, |x, y| {
                let base = 60 + (x / 2) as u8;
                let stripe = if striped && (y / 16) % 2 == 0 { 14 } else { 0 };
                image::Luma([base + stripe])
            });
            feature(&DynamicImage::ImageLuma8(image)).unwrap()
        };
        let plain = gradient(false);
        let striped = gradient(true);
        let difference = plain.hash ^ striped.hash;
        assert_eq!(difference as u64, 0);
        assert!((difference >> 64).count_ones() > 6);
        assert!(!stacks::similar(&plain, &striped));
    }

    #[test]
    fn quality_is_a_sharpness_exposure_heuristic_and_uniform_frames_are_rejected() {
        let mut im = image::RgbImage::new(256, 192);
        for (x, y, p) in im.enumerate_pixels_mut() {
            let v = if (x / 12 + y / 12) % 2 == 0 { 45 } else { 210 };
            *p = image::Rgb([v, v, 130]);
        }
        let im = DynamicImage::ImageRgb8(im);
        let sharp = feature(&im).unwrap();
        let blurred = feature(&im.blur(3.)).unwrap();
        assert!(sharp.quality > blurred.quality);
        let same = feature(&im.brighten(2)).unwrap();
        assert!(stacks::similar(&sharp, &same));
        assert!(feature(&DynamicImage::new_rgb8(512, 384)).is_none());
    }
}
