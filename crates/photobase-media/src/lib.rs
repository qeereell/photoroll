use image::{DynamicImage, ImageBuffer, ImageReader};
use photobase_core::{
    catalog::{get_photo, save_details, PhotoDetails, PhotoItem},
    source_stamp::{stamp_changed, SourceMetadata},
    Result,
};
use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
pub mod bursts;
pub mod profile;
pub mod raw;
fn capture_date(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 19
        || !value.is_ascii()
        || bytes[4] != b':'
        || bytes[7] != b':'
        || bytes[10] != b' '
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    Some(format!(
        "{}-{}-{}T{}",
        &value[..4],
        &value[5..7],
        &value[8..10],
        &value[11..]
    ))
}
#[derive(Debug, Serialize)]
pub struct Preview {
    pub path: PathBuf,
    pub details: PhotoDetails,
    pub cache_hit: bool,
    pub stack_changed: bool,
    #[serde(skip)]
    pub capture_date_changed: bool,
}
fn text(exif: &exif::Exif, tag: exif::Tag) -> Option<String> {
    match &exif.get_field(tag, exif::In::PRIMARY)?.value {
        exif::Value::Ascii(values) => {
            let value = String::from_utf8_lossy(values.first()?)
                .trim_matches(char::from(0))
                .trim()
                .to_owned();
            (!value.is_empty()).then_some(value)
        }
        _ => None,
    }
}
fn coordinate(exif: &exif::Exif, value_tag: exif::Tag, reference_tag: exif::Tag) -> Option<f64> {
    let exif::Value::Rational(parts) = &exif.get_field(value_tag, exif::In::PRIMARY)?.value else {
        return None;
    };
    if parts.len() != 3 || parts.iter().any(|p| p.denom == 0) {
        return None;
    }
    let mut value = parts[0].to_f64() + parts[1].to_f64() / 60.0 + parts[2].to_f64() / 3600.0;
    let reference = text(exif, reference_tag)?;
    if reference == "S" || reference == "W" {
        value = -value;
    }
    let bound = if value_tag == exif::Tag::GPSLatitude {
        90.0
    } else {
        180.0
    };
    value
        .is_finite()
        .then_some(value)
        .filter(|v| v.abs() <= bound)
}
fn exif_details(path: &Path, io: &mut u128) -> PhotoDetails {
    let mut details = PhotoDetails {
        width: 0,
        height: 0,
        taken_at: None,
        make: None,
        model: None,
        latitude: None,
        longitude: None,
        orientation: 1,
    };
    if let Ok(file) = File::open(path) {
        let reader = profile::file_io(file, io);
        if let Ok(exif) = exif::Reader::new().read_from_container(&mut BufReader::new(reader)) {
            details.make = text(&exif, exif::Tag::Make);
            details.model = text(&exif, exif::Tag::Model);
            details.orientation = exif
                .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
                .filter(|n| (1..=8).contains(n))
                .unwrap_or(1);
            details.taken_at =
                text(&exif, exif::Tag::DateTimeOriginal).and_then(|s| capture_date(&s));
            details.latitude = coordinate(&exif, exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef);
            details.longitude =
                coordinate(&exif, exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef);
        }
    }
    details
}
fn decode_jpeg(reader: impl Read, edge: u32, details: &mut PhotoDetails) -> Result<DynamicImage> {
    let mut decoder = jpeg_decoder::Decoder::new(reader);
    decoder.set_max_decoding_buffer_size(128 * 1024 * 1024);
    decoder.read_info()?;
    let original = decoder.info().ok_or("JPEG has no dimensions")?;
    details.width = u32::from(original.width);
    details.height = u32::from(original.height);
    decoder.scale(edge as u16, edge as u16)?;
    let pixels = decoder.decode()?;
    let info = decoder.info().ok_or("JPEG has no dimensions")?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    Ok(match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => DynamicImage::ImageRgb8(
            ImageBuffer::from_raw(width, height, pixels).ok_or("Invalid JPEG pixel data")?,
        ),
        jpeg_decoder::PixelFormat::L8 => DynamicImage::ImageLuma8(
            ImageBuffer::from_raw(width, height, pixels).ok_or("Invalid JPEG pixel data")?,
        ),
        _ => return Err("Этот вариант JPEG пока не поддерживается".into()),
    })
}
pub fn is_heic(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("heic") || s.eq_ignore_ascii_case("heif"))
}
fn decode_heic(path: &Path, details: &mut PhotoDetails) -> Result<DynamicImage> {
    let data = fs::read(path)?;
    let decoded =
        hpvcd::decode_heic(&data).map_err(|e| format!("Ошибка декодирования HEIC: {e:?}"))?;

    if let Some(ref exif_bytes) = decoded.exif {
        let tiff_bytes = if let Some(pos) = exif_bytes
            .windows(4)
            .position(|w| w == b"II*\0" || w == b"MM\0*")
        {
            &exif_bytes[pos..]
        } else {
            &exif_bytes[..]
        };
        if let Ok(exif) = exif::Reader::new().read_raw(tiff_bytes.to_vec()) {
            details.make = text(&exif, exif::Tag::Make);
            details.model = text(&exif, exif::Tag::Model);
            if let Some(orient) = exif
                .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
                .filter(|n| (1..=8).contains(n))
            {
                details.orientation = orient;
            }
            details.taken_at =
                text(&exif, exif::Tag::DateTimeOriginal).and_then(|s| capture_date(&s));
            details.latitude = coordinate(&exif, exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef);
            details.longitude =
                coordinate(&exif, exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef);
        }
    }

    let container_orientation = match decoded.orientation {
        hpvcd::Orientation::Normal => 1,
        hpvcd::Orientation::FlipH => 2,
        hpvcd::Orientation::Rotate180 => 3,
        hpvcd::Orientation::FlipV => 4,
        hpvcd::Orientation::Transpose => 5,
        hpvcd::Orientation::Rotate90 => 6,
        hpvcd::Orientation::Transverse => 7,
        hpvcd::Orientation::Rotate270 => 8,
    };

    if details.orientation == 1 {
        details.orientation = container_orientation;
    }

    let mut dynamic_image = match decoded.pixels {
        hpvcd::ImageBuffer::Rgb8(pixels) => {
            if let Some(ref alpha) = decoded.alpha {
                let alpha_bytes = match alpha {
                    hpvcd::SampleBuf::U8(a) => a.clone(),
                    hpvcd::SampleBuf::U16(a) => {
                        let shift = decoded.bit_depth.minus8();
                        a.iter().map(|&v| (v >> shift) as u8).collect()
                    }
                };
                if alpha_bytes.len() == (decoded.width as usize * decoded.height as usize) {
                    let mut rgba =
                        Vec::with_capacity(decoded.width as usize * decoded.height as usize * 4);
                    for (rgb, &a) in pixels.as_chunks::<3>().0.iter().zip(alpha_bytes.iter()) {
                        rgba.extend_from_slice(rgb);
                        rgba.push(a);
                    }
                    ImageBuffer::from_raw(decoded.width, decoded.height, rgba)
                        .map(DynamicImage::ImageRgba8)
                        .ok_or("Неверный размер буфера RGBA8")?
                } else {
                    ImageBuffer::from_raw(decoded.width, decoded.height, pixels)
                        .map(DynamicImage::ImageRgb8)
                        .ok_or("Неверный размер буфера RGB8")?
                }
            } else {
                ImageBuffer::from_raw(decoded.width, decoded.height, pixels)
                    .map(DynamicImage::ImageRgb8)
                    .ok_or("Неверный размер буфера RGB8")?
            }
        }
        hpvcd::ImageBuffer::Rgb16(pixels) => {
            let shift = decoded.bit_depth.minus8();
            let rgb8: Vec<u8> = pixels.into_iter().map(|v| (v >> shift) as u8).collect();
            ImageBuffer::from_raw(decoded.width, decoded.height, rgb8)
                .map(DynamicImage::ImageRgb8)
                .ok_or("Неверный размер буфера RGB16")?
        }
        hpvcd::ImageBuffer::Luma8(pixels) => {
            ImageBuffer::from_raw(decoded.width, decoded.height, pixels)
                .map(DynamicImage::ImageLuma8)
                .ok_or("Неверный размер буфера Luma8")?
        }
        hpvcd::ImageBuffer::Luma16(pixels) => {
            let shift = decoded.bit_depth.minus8();
            let luma8: Vec<u8> = pixels.into_iter().map(|v| (v >> shift) as u8).collect();
            ImageBuffer::from_raw(decoded.width, decoded.height, luma8)
                .map(DynamicImage::ImageLuma8)
                .ok_or("Неверный размер буфера Luma16")?
        }
    };

    if let Some(ref clap) = decoded.clean_aperture {
        if clap.width_d != 0 && clap.height_d != 0 && clap.horiz_off_d != 0 && clap.vert_off_d != 0
        {
            let crop_w = clap.width_n / clap.width_d;
            let crop_h = clap.height_n / clap.height_d;
            if crop_w > 0
                && crop_h > 0
                && crop_w <= dynamic_image.width()
                && crop_h <= dynamic_image.height()
            {
                let center_x = (dynamic_image.width() as f64 - 1.0) / 2.0
                    + (clap.horiz_off_n as f64 / clap.horiz_off_d as f64);
                let center_y = (dynamic_image.height() as f64 - 1.0) / 2.0
                    + (clap.vert_off_n as f64 / clap.vert_off_d as f64);
                let left = ((center_x - (crop_w as f64 - 1.0) / 2.0).round() as i64).max(0) as u32;
                let top = ((center_y - (crop_h as f64 - 1.0) / 2.0).round() as i64).max(0) as u32;
                let left = left.min(dynamic_image.width() - crop_w);
                let top = top.min(dynamic_image.height() - crop_h);
                dynamic_image = dynamic_image.crop_imm(left, top, crop_w, crop_h);
            }
        }
    }

    if container_orientation != 1 {
        let inverse = match container_orientation {
            6 => 8,
            8 => 6,
            other => other,
        };
        if let Some(inv_orient) = image::metadata::Orientation::from_exif(inverse as u8) {
            dynamic_image.apply_orientation(inv_orient);
        }
    }

    if (5..=8).contains(&container_orientation) {
        details.width = dynamic_image.height();
        details.height = dynamic_image.width();
    } else {
        details.width = dynamic_image.width();
        details.height = dynamic_image.height();
    }

    Ok(dynamic_image)
}
fn decode_standard(
    mut reader: ImageReader<BufReader<File>>,
    details: &mut PhotoDetails,
) -> Result<DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    reader.limits(limits);
    let decoded = reader.decode()?;
    details.width = decoded.width();
    details.height = decoded.height();
    Ok(decoded)
}

fn decode_photo_jpeg(
    path: &Path,
    bytes: u64,
    edge: u32,
    details: &mut PhotoDetails,
    io: &mut u128,
) -> Result<DynamicImage> {
    let mut file = profile::file_io(File::open(path)?, io);
    const MAX_BUFFERED_JPEG: u64 = 8 * 1024 * 1024;
    if bytes <= MAX_BUFFERED_JPEG {
        // The entropy decoder reads many individual bytes. A slice removes the
        // BufReader fast-path overhead while using the same JPEG decoder.
        let mut encoded = Vec::with_capacity(bytes as usize);
        if (&mut file).take(bytes).read_to_end(&mut encoded).is_ok() {
            return decode_jpeg(encoded.as_slice(), edge, details);
        }
        // A read past the JPEG end marker can fail even when streaming succeeds.
        file.rewind()?;
    }
    decode_jpeg(BufReader::new(file), edge, details)
}

fn decode(
    path: &Path,
    bytes: u64,
    edge: u32,
    details: &mut PhotoDetails,
    timing: &mut profile::Timer,
) -> Result<DynamicImage> {
    let jpeg = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("jpg") || s.eq_ignore_ascii_case("jpeg"));
    let mut io = 0;
    let mut decoded = if raw::is_raw(path) {
        let info = raw::inspect(path)?;
        *details = info.details;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(info.jpeg.offset))?;
        decode_jpeg(BufReader::new(file.take(info.jpeg.length)), edge, details)?
    } else if jpeg {
        match decode_photo_jpeg(path, bytes, edge, details, &mut io) {
            Ok(decoded) => decoded,
            Err(jpeg_error) => {
                // A byte-identical copy can have a different filename extension.
                let reader = ImageReader::open(path)?.with_guessed_format()?;
                match reader.format() {
                    Some(format) if format != image::ImageFormat::Jpeg => {
                        decode_standard(reader, details)?
                    }
                    _ => return Err(jpeg_error),
                }
            }
        }
    } else if is_heic(path) {
        decode_heic(path, details)?
    } else {
        decode_standard(ImageReader::open(path)?.with_guessed_format()?, details)?
    };
    timing.io("decode_read", io);
    timing.begin("orient_resize");
    let orientation = image::metadata::Orientation::from_exif(details.orientation as u8)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    decoded.apply_orientation(orientation);
    if (5..=8).contains(&details.orientation) {
        std::mem::swap(&mut details.width, &mut details.height);
    }
    Ok(if decoded.width() > edge || decoded.height() > edge {
        decoded.thumbnail(edge, edge)
    } else {
        decoded
    })
}
pub fn preview(database: &Path, cache: &Path, id: i64, edge: u32) -> Result<Preview> {
    if !matches!(edge, 512 | 2048) {
        return Err("Invalid preview size".into());
    }
    render_preview(database, cache, id, edge, true)
}
/// Decode an oriented image directly in memory up to `edge` bounding box.
/// No disk caching is performed for the requested edge.
pub fn decode_image(database: &Path, id: i64, edge: u32) -> Result<(DynamicImage, PhotoDetails)> {
    let photo = get_photo(database, id)?;
    decode_photo(database, &photo, edge)
}

/// Decode the queued revision and commit its metadata before returning the pixels.
pub fn decode_photo(
    database: &Path,
    photo: &PhotoItem,
    edge: u32,
) -> Result<(DynamicImage, PhotoDetails)> {
    let mut timing = profile::Timer::analysis(photo.id, "face_source");
    timing.begin("source_stat");
    let metadata = checked_source(photo, SourceMetadata::read(&photo.path)?)?;
    timing.begin("exif");
    let mut io = 0;
    let mut details = if raw::is_raw(&photo.path) || is_heic(&photo.path) {
        PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        }
    } else {
        exif_details(&photo.path, &mut io)
    };
    timing.io("exif_read", io);
    timing.begin("decode");
    let decoded = decode(
        &photo.path,
        metadata.size,
        edge,
        &mut details,
        &mut timing,
    )?;
    timing.begin("source_recheck");
    if !metadata.same_version(&SourceMetadata::read(&photo.path)?) {
        return Err("Файл изменился во время чтения. Обновите папку.".into());
    }
    timing.begin("save_details");
    if !save_details(database, photo, &details)? {
        return Err("Версия файла в каталоге изменилась. Повторите анализ.".into());
    }
    timing.success(false);
    Ok((decoded, details))
}

fn checked_source(photo: &PhotoItem, metadata: SourceMetadata) -> Result<SourceMetadata> {
    if metadata.size != photo.size_bytes || metadata.modified_key() != photo.modified_ns
        || stamp_changed(photo.source_stamp, metadata.stamp)
    {
        return Err("Файл изменился. Обновите папку, чтобы увидеть новую версию.".into());
    }
    Ok(metadata)
}
/// Publish a 512 thumbnail for the revision already validated by `decode_photo`.
pub fn ensure_512_thumbnail(
    cache: &Path,
    photo: &PhotoItem,
    image: &DynamicImage,
) -> Result<()> {
    let output = cache.join(format!(
        "v2-{}-{}-512.jpg",
        photo.id, photo.content_revision
    ));
    if output.is_file() {
        return Ok(());
    }
    fs::create_dir_all(cache)?;
    let resized;
    let thumb = if image.width() > 512 || image.height() > 512 {
        resized = image.thumbnail(512, 512);
        &resized
    } else {
        image
    };
    static NEXT_WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (temporary, file) = loop {
        let sequence = NEXT_WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = output.with_extension(format!("jpg.{}.{sequence}.tmp", std::process::id()));
        match File::create_new(&candidate) {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    };
    struct Temporary(PathBuf);
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let cleanup = Temporary(temporary);
    let mut writer = BufWriter::new(file);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 85).encode_image(thumb)?;
    writer.flush()?;
    drop(writer);
    if checked_source(photo, SourceMetadata::read(&photo.path)?).is_err() {
        return Ok(());
    }
    let _ = fs::rename(&cleanup.0, &output);
    Ok(())
}
/// RAW is displayed using its full-sized embedded JPEG, never sensor demosaicing.
pub fn original(database: &Path, cache: &Path, id: i64) -> Result<PathBuf> {
    let photo = get_photo(database, id)?;
    if raw::is_raw(&photo.path) || is_heic(&photo.path) {
        Ok(render_preview_with_cache(database, cache, id, 32768, true)?.path)
    } else {
        Ok(photo.path)
    }
}
pub fn refresh_preview(database: &Path, cache: &Path, id: i64, edge: u32) -> Result<Preview> {
    if !matches!(edge, 512 | 2048) {
        return Err("Invalid preview size".into());
    }
    render_preview(database, cache, id, edge, false)
}
fn render_preview(
    database: &Path,
    cache: &Path,
    id: i64,
    edge: u32,
    use_cache: bool,
) -> Result<Preview> {
    let result = render_preview_with_cache(database, cache, id, edge, use_cache)?;
    if edge == 512 {
        return analyze_burst(database, cache, id, result);
    }
    Ok(result)
}

fn analyze_burst(database: &Path, cache: &Path, id: i64, mut preview: Preview) -> Result<Preview> {
    // Photos without a capture timestamp cannot join a burst.
    if preview.details.taken_at.is_some() {
        preview.stack_changed = bursts::analyze_one(database, cache, id)?;
    }
    Ok(preview)
}

fn render_preview_with_cache(
    database: &Path,
    cache: &Path,
    id: i64,
    edge: u32,
    use_cache: bool,
) -> Result<Preview> {
    prepare_preview(database, cache, id, edge, use_cache)?.publish(database)
}

struct TemporaryPreview(PathBuf);

impl Drop for TemporaryPreview {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct UnpublishedPreview {
    temporary: TemporaryPreview,
    output: PathBuf,
    photo: PhotoItem,
    metadata: SourceMetadata,
    details: PhotoDetails,
    timing: profile::Timer,
}

enum PreparedPreview {
    Cached(Preview),
    New(Box<UnpublishedPreview>),
}

/// A prepared 512px JPEG. Dropping it before publishing discards its temporary file.
pub struct PreparedThumbnail {
    id: i64,
    prepared: PreparedPreview,
}

pub fn prepare_thumbnail(
    database: &Path,
    cache: &Path,
    id: i64,
    use_cache: bool,
) -> Result<PreparedThumbnail> {
    let prepared = prepare_preview(database, cache, id, 512, use_cache)?;
    Ok(PreparedThumbnail { id, prepared })
}

impl PreparedThumbnail {
    pub fn publish(self, database: &Path, cache: &Path) -> Result<bool> {
        let preview = self.prepared.publish(database)?;
        Ok(analyze_burst(database, cache, self.id, preview)?.cache_hit)
    }
}

fn prepare_preview(
    database: &Path,
    cache: &Path,
    id: i64,
    edge: u32,
    use_cache: bool,
) -> Result<PreparedPreview> {
    let mut timing = profile::Timer::new(id);
    let photo = get_photo(database, id)?;
    timing.begin("source_cache_stat");
    checked_source(&photo, SourceMetadata::from_metadata(&fs::metadata(&photo.path)?)?)?;
    fs::create_dir_all(cache)?;
    let output = cache.join(format!(
        "v2-{}-{}-{edge}.jpg",
        photo.id, photo.content_revision
    ));
    if use_cache && output.is_file() {
        if let Some(details) = photo.details {
            timing.success(true);
            return Ok(PreparedPreview::Cached(Preview {
                path: output,
                details,
                cache_hit: true,
                stack_changed: false,
                capture_date_changed: false,
            }));
        }
    }
    timing.begin("source_revision_stat");
    let metadata = checked_source(&photo, SourceMetadata::read(&photo.path)?)?;
    // kamadak-exif's TIFF container path reads the entire source. RAW uses seek-based metadata.
    timing.begin("exif");
    let mut io = 0;
    let mut details = if raw::is_raw(&photo.path) || is_heic(&photo.path) {
        PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        }
    } else {
        exif_details(&photo.path, &mut io)
    };
    timing.io("exif_read", io);
    timing.begin("decode");
    let decoded = decode(&photo.path, metadata.size, edge, &mut details, &mut timing)?;
    timing.begin("source_recheck");
    if !metadata.same_version(&SourceMetadata::read(&photo.path)?) {
        return Err("Файл изменился во время чтения. Обновите папку.".into());
    }
    // Foreground and background may request the same uncached photo concurrently.
    // Every writer owns a unique temporary file and publishes a complete JPEG atomically.
    timing.begin("cache_create");
    static NEXT_WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (temporary, file) = loop {
        let sequence = NEXT_WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = output.with_extension(format!("jpg.{}.{sequence}.tmp", std::process::id()));
        match File::create_new(&candidate) {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    };
    let temporary = TemporaryPreview(temporary);
    let mut io = 0;
    let mut writer = BufWriter::new(profile::file_io(file, &mut io));
    timing.begin("encode");
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 85).encode_image(&decoded)?;
    let encode_io = writer.get_ref().micros();
    timing.io("encode_write", encode_io);
    timing.begin("cache_flush");
    writer.flush()?;
    drop(writer);
    timing.io("flush_write", io - encode_io);
    Ok(PreparedPreview::New(Box::new(UnpublishedPreview {
        temporary,
        output,
        photo,
        metadata,
        details,
        timing,
    })))
}

impl PreparedPreview {
    fn publish(self, database: &Path) -> Result<Preview> {
        let pending = match self {
            Self::Cached(preview) => return Ok(preview),
            Self::New(pending) => pending,
        };
        let UnpublishedPreview {
            temporary,
            output,
            photo,
            metadata,
            details,
            mut timing,
        } = *pending;
        timing.begin("source_recheck_after_write");
        if !metadata.same_version(&SourceMetadata::read(&photo.path)?) {
            return Err("Файл изменился во время подготовки превью. Обновите папку.".into());
        }
        timing.begin("details_sql");
        if !save_details(database, &photo, &details)? {
            return Err("Версия файла в каталоге изменилась. Повторите просмотр.".into());
        }
        timing.begin("publish");
        if let Err(err) = fs::rename(&temporary.0, &output) {
            // Windows refuses to replace an existing file. Another writer may have won.
            if !output.is_file() {
                return Err(err.into());
            }
        }
        let previous_date = photo.details.as_ref().and_then(|d| d.taken_at.as_ref());
        let capture_date_changed = previous_date != details.taken_at.as_ref();
        timing.success(false);
        Ok(Preview {
            path: output,
            details,
            cache_hit: false,
            stack_changed: false,
            capture_date_changed,
        })
    }
}
/// Bounded LRU cleanup for viewer previews (2048 and 32768) in the thumbnails directory.
/// Keeps gallery 512 thumbnails and user portraits in faces/ intact.
pub fn cleanup_preview_cache(cache: &Path, budget_bytes: u64) -> Result<u64> {
    if !cache.is_dir() {
        return Ok(0);
    }
    let entries = fs::read_dir(cache)?;
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = match path.file_name().and_then(|s| s.to_str()) {
            Some(n) => n,
            None => continue,
        };
        // Only clean up viewer previews: 2048 and 32768, ignore 512 and subdirs like faces/
        if name.ends_with("-2048.jpg") || name.ends_with("-32768.jpg") {
            if let Ok(meta) = entry.metadata() {
                let len = meta.len();
                total_bytes += len;
                let accessed = meta
                    .accessed()
                    .or_else(|_| meta.modified())
                    .unwrap_or(UNIX_EPOCH);
                files.push((path, len, accessed));
            }
        }
    }
    if total_bytes <= budget_bytes {
        return Ok(0);
    }
    // Sort oldest accessed first
    files.sort_by_key(|(_, _, accessed)| *accessed);
    let mut deleted_bytes = 0u64;
    for (path, len, _) in files {
        if total_bytes <= budget_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
            deleted_bytes += len;
        }
    }
    Ok(deleted_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_heic_case_insensitivity() {
        assert!(is_heic(Path::new("photo.heic")));
        assert!(is_heic(Path::new("photo.HEIC")));
        assert!(is_heic(Path::new("photo.heif")));
        assert!(is_heic(Path::new("photo.HEIF")));
        assert!(is_heic(Path::new("photo.Heic")));
        assert!(is_heic(Path::new("photo.hEiF")));
        assert!(!is_heic(Path::new("photo.jpg")));
        assert!(!is_heic(Path::new("photo.jpeg")));
        assert!(!is_heic(Path::new("photo.png")));
        assert!(!is_heic(Path::new("photo.webp")));
        assert!(!is_heic(Path::new("no_extension")));
    }

    #[test]
    fn test_decode_heic_iphone_exif_and_orientation() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/iphone_7.heic");
        let mut details = PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        };
        let decoded = decode_heic(&fixture, &mut details).expect("iphone_7.heic must decode");
        assert_eq!(details.make.as_deref(), Some("Apple"));
        assert_eq!(details.model.as_deref(), Some("iPhone 7"));
        assert_eq!(details.orientation, 6);
        assert_eq!(details.taken_at.as_deref(), Some("2018-09-10T12:16:13"));
        assert!(details.latitude.is_some());
        assert!(details.longitude.is_some());
        let lat = details.latitude.unwrap();
        let lon = details.longitude.unwrap();
        assert!((lat - 34.797).abs() < 0.01, "Expected ~34.797, got {lat}");
        assert!((lon - 134.764).abs() < 0.01, "Expected ~134.764, got {lon}");
        assert_eq!(decoded.width(), 4032);
        assert_eq!(decoded.height(), 3024);
    }

    #[test]
    fn test_decode_heic_clap_dimensions() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rainbow.heic");
        let mut details = PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        };
        let decoded = decode_heic(&fixture, &mut details).expect("rainbow.heic must decode");
        assert_eq!(decoded.width(), 451);
        assert_eq!(decoded.height(), 461);
        assert_eq!(details.width, 451);
        assert_eq!(details.height, 461);
    }

    #[test]
    fn test_decode_heic_with_alpha() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/with_alpha.heic");
        let mut details = PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        };
        let decoded = decode_heic(&fixture, &mut details).expect("with_alpha.heic must decode");
        assert_eq!(decoded.width(), 512);
        assert_eq!(decoded.height(), 512);
        assert!(matches!(decoded, DynamicImage::ImageRgba8(_)));
    }

    #[test]
    fn test_corrupt_heic_returns_error() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/corrupted.heic");
        let mut details = PhotoDetails {
            width: 0,
            height: 0,
            taken_at: None,
            make: None,
            model: None,
            latitude: None,
            longitude: None,
            orientation: 1,
        };
        assert!(decode_heic(&fixture, &mut details).is_err());
    }
}
