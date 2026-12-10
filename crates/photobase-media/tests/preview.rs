use image::{ImageBuffer, Rgb};
use photobase_core::{
    catalog::{self, GalleryQuery},
    scan_folder, ScanControl,
};
use photobase_media::{decode_photo, ensure_512_thumbnail, preview};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    workspace: PathBuf,
    root: PathBuf,
    database: PathBuf,
    cache: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join("photobase-media-tests");
        let unique = format!(
            "{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let workspace = base.join(unique);
        let root = workspace.join("Фотографии");
        fs::create_dir_all(&root).unwrap();
        Self {
            base,
            root,
            database: workspace.join("catalog.sqlite"),
            cache: workspace.join("cache"),
            workspace,
        }
    }
    fn scan(&self) -> i64 {
        scan_folder(&self.root, &self.database, &ScanControl::default(), |_| {}).unwrap();
        catalog::list_photos(
            &self.database,
            &GalleryQuery {
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .items[0]
            .id
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(base), Ok(target)) = (self.base.canonicalize(), self.workspace.canonicalize()) {
            assert!(target.starts_with(&base) && target != base);
            let _ = fs::remove_dir_all(target);
        }
    }
}

#[test]
fn face_thumbnail_reuse_keeps_pixels_with_its_source_revision() {
    let f = Fixture::new();
    let source = f.root.join("queued.jpg");
    ImageBuffer::from_pixel(800, 600, Rgb([120u8, 40, 90]))
        .save(&source)
        .unwrap();
    let id = f.scan();
    let queued = catalog::get_photo(&f.database, id).unwrap();
    let (decoded, _) = decode_photo(&f.database, &queued, 2048).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (800, 600));

    ensure_512_thumbnail(&f.cache, &queued, &decoded).unwrap();
    let first = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(first.cache_hit);
    assert_eq!(image::image_dimensions(&first.path).unwrap(), (512, 384));
    let mut expected = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut expected, 85)
        .encode_image(&decoded.thumbnail(512, 512))
        .unwrap();
    assert_eq!(fs::read(&first.path).unwrap(), expected);

    fs::remove_file(&first.path).unwrap();
    ImageBuffer::from_pixel(640, 480, Rgb([12u8, 18, 30]))
        .save(&source)
        .unwrap();
    assert_eq!(f.scan(), id);
    let updated = catalog::get_photo(&f.database, id).unwrap();
    assert_ne!(queued.content_revision, updated.content_revision);
    assert!(decode_photo(&f.database, &queued, 2048).is_err());
    ensure_512_thumbnail(&f.cache, &queued, &decoded).unwrap();
    assert!(!first.path.exists());
    assert!(!preview(&f.database, &f.cache, id, 512).unwrap().cache_hit);
}

#[test]
fn concurrent_first_requests_publish_complete_shared_preview_and_remove_owned_temporaries() {
    let f = Fixture::new();
    let source = f.root.join("concurrent.jpg");
    ImageBuffer::from_fn(1600, 1200, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 90u8])
    })
    .save(&source)
    .unwrap();
    let original = fs::read(&source).unwrap();
    let id = f.scan();
    for _ in 0..4 {
        let barrier = std::sync::Barrier::new(2);
        let values = std::thread::scope(|scope| {
            let handles = (0..2)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        preview(&f.database, &f.cache, id, 2048).unwrap()
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(values[0].path, values[1].path);
        for value in &values {
            let decoded = image::open(&value.path).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (1600, 1200));
        }
        assert_eq!(
            fs::read_dir(&f.cache)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"))
                .count(),
            0
        );
        fs::remove_file(&values[0].path).unwrap();
    }
    assert_eq!(original, fs::read(source).unwrap());
}

#[test]
fn scaled_jpeg_preview_is_cached_without_changing_the_source() {
    let f = Fixture::new();
    let source = f.root.join("Портрет.JPG");
    let image = ImageBuffer::from_fn(1600, 1200, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 120u8])
    });
    image.save(&source).unwrap();
    let bytes = fs::read(&source).unwrap();
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    let id = f.scan();
    let first = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(!first.cache_hit);
    assert_eq!((first.details.width, first.details.height), (1600, 1200));
    let dimensions = image::image_dimensions(&first.path).unwrap();
    assert_eq!(dimensions, (512, 384));
    let cache_modified = fs::metadata(&first.path).unwrap().modified().unwrap();
    let repeated = preview(&f.database, &f.cache, id, 512).unwrap();
    assert!(repeated.cache_hit);
    assert_eq!(
        fs::metadata(repeated.path).unwrap().modified().unwrap(),
        cache_modified
    );
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::metadata(source).unwrap().modified().unwrap(), modified);
    assert!(catalog::get_photo(&f.database, id)
        .unwrap()
        .details
        .is_some());
}

#[test]
fn exif_rotation_is_applied_and_oriented_dimensions_are_saved() {
    let f = Fixture::new();
    let source = f.root.join("rotated.jpg");
    ImageBuffer::from_fn(64, 32, |x, _| {
        if x < 32 {
            Rgb([0u8, 0, 240])
        } else {
            Rgb([240, 0, 0])
        }
    })
    .save(&source)
    .unwrap();
    let original = fs::read(&source).unwrap();
    let mut payload =
        b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
    let length = u16::try_from(payload.len() + 2).unwrap();
    let mut oriented = vec![0xff, 0xd8, 0xff, 0xe1];
    oriented.extend(length.to_be_bytes());
    oriented.append(&mut payload);
    oriented.extend(&original[2..]);
    fs::write(&source, &oriented).unwrap();
    let id = f.scan();
    let result = preview(&f.database, &f.cache, id, 512).unwrap();
    assert_eq!(result.details.orientation, 6);
    assert_eq!((result.details.width, result.details.height), (32, 64));
    let output = image::open(result.path).unwrap().to_rgb8();
    assert_eq!(output.dimensions(), (32, 64));
    assert!(output.get_pixel(16, 5)[2] > 200);
    assert!(output.get_pixel(16, 58)[0] > 200);
}

#[test]
fn changed_or_invalid_sources_do_not_create_a_valid_preview() {
    let f = Fixture::new();
    let source = f.root.join("broken.jpg");
    fs::write(&source, b"not a jpeg").unwrap();
    let id = f.scan();
    assert!(preview(&f.database, &f.cache, id, 512).is_err());
    assert!(catalog::get_photo(&f.database, id)
        .unwrap()
        .details
        .is_none());
    fs::write(&source, b"changed without a rescan").unwrap();
    let error = preview(&f.database, &f.cache, id, 512).unwrap_err();
    assert!(error.to_string().contains("изменился"));
    assert!(preview(&f.database, &f.cache, id, 999).is_err());
    assert_eq!(fs::read_dir(&f.cache).unwrap().count(), 0);
}

#[test]
fn raw_preview_and_full_jpeg_preserve_orientation_cache_and_source() {
    let f = Fixture::new();
    let source = f.root.join("Камера.CR2");
    let mut jpeg = Vec::new();
    let image =
        image::DynamicImage::ImageRgb8(ImageBuffer::from_pixel(1600, 1200, Rgb([25, 90, 150])));
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&image)
        .unwrap();
    let mut bytes = b"II*\0\x08\0\0\0".to_vec();
    bytes.extend(5u16.to_le_bytes());
    for (tag, value) in [
        (0x0103u16, 6u32),
        (0x0106, 6),
        (0x0111, 74),
        (0x0117, jpeg.len() as u32),
        (0x0112, 6),
    ] {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(4u16.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(jpeg);
    // A payload after the preview must never be mistaken for image pixels.
    bytes.resize(bytes.len() + 8 * 1024 * 1024, 0x55);
    fs::write(&source, &bytes).unwrap();
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    let id = f.scan();
    let inspected = photobase_media::raw::inspect(&source).unwrap();
    assert!(inspected.metadata_bytes_read < 32 * 1024);
    let thumbnail = preview(&f.database, &f.cache, id, 512).unwrap();
    assert_eq!(
        (thumbnail.details.width, thumbnail.details.height),
        (1200, 1600)
    );
    assert_eq!(image::image_dimensions(thumbnail.path).unwrap(), (384, 512));
    assert!(preview(&f.database, &f.cache, id, 512).unwrap().cache_hit);
    let full = photobase_media::original(&f.database, &f.cache, id).unwrap();
    assert!(full.starts_with(&f.cache));
    assert_eq!(image::image_dimensions(full).unwrap(), (1200, 1600));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::metadata(source).unwrap().modified().unwrap(), modified);
}
