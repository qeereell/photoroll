//! Bounded, seek-based access to JPEG previews in classic TIFF-based RAW files.
//! No sensor data, MakerNotes, or complete RAW file is loaded into memory.
use photobase_core::{catalog::PhotoDetails, Result};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const METADATA_BUDGET: u64 = 1024 * 1024;
pub const MAX_JPEG_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IFDS: usize = 64;
const MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Serialize)]
pub struct EmbeddedJpeg {
    pub offset: u64,
    pub length: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize)]
pub struct RawPreviewInfo {
    pub jpeg: EmbeddedJpeg,
    /// Dimensions describe the JPEG preview, not developed sensor pixels.
    pub details: PhotoDetails,
    pub metadata_bytes_read: u64,
}

pub fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        ["cr2", "nef", "arw", "dng"]
            .iter()
            .any(|ext| s.eq_ignore_ascii_case(ext))
    })
}

struct Budget<R> {
    inner: R,
    read: u64,
}
impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let remaining = METADATA_BUDGET.saturating_sub(self.read) as usize;
        if remaining == 0 {
            return Err(io::Error::other("RAW metadata exceeds read budget"));
        }
        let limit = buffer.len().min(remaining);
        let count = self.inner.read(&mut buffer[..limit])?;
        self.read += count as u64;
        Ok(count)
    }
}
impl<R: Seek> Seek for Budget<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Directory {
    Image,
    Exif,
    Gps,
}

#[derive(Clone)]
struct Field {
    tag: u16,
    kind: u16,
    count: u32,
    value: [u8; 4],
}

struct Tiff<R> {
    reader: Budget<R>,
    length: u64,
    little: bool,
}
impl<R: Read + Seek> Tiff<R> {
    fn u16(&self, value: [u8; 2]) -> u16 {
        if self.little {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        }
    }
    fn u32(&self, value: [u8; 4]) -> u32 {
        if self.little {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        }
    }
    fn range(&self, offset: u64, length: u64) -> Result<()> {
        if offset < 8
            || offset
                .checked_add(length)
                .is_none_or(|end| end > self.length)
        {
            return Err("RAW contains an invalid TIFF range".into());
        }
        Ok(())
    }
    fn at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<()> {
        self.range(offset, buffer.len() as u64)?;
        self.reader.seek(SeekFrom::Start(offset))?;
        self.reader.read_exact(buffer)?;
        Ok(())
    }
    fn data(&mut self, field: &Field, max: usize) -> Result<Vec<u8>> {
        let unit = match field.kind {
            1 | 2 | 7 => 1,
            3 => 2,
            4 | 13 => 4,
            5 => 8,
            _ => return Ok(Vec::new()),
        };
        let length = (field.count as usize)
            .checked_mul(unit)
            .ok_or("TIFF value overflow")?;
        if length > max {
            return Err("RAW metadata field exceeds limit".into());
        }
        if length <= 4 {
            return Ok(field.value[..length].to_vec());
        }
        let mut bytes = vec![0; length];
        self.at(u64::from(self.u32(field.value)), &mut bytes)?;
        Ok(bytes)
    }
    fn numbers(&mut self, field: &Field, max: usize) -> Result<Vec<u32>> {
        if !matches!(field.kind, 3 | 4 | 13) {
            return Ok(Vec::new());
        }
        let data = self.data(field, max * 4)?;
        Ok(if field.kind == 3 {
            data.as_chunks::<2>()
                .0
                .iter()
                .map(|v| u32::from(self.u16(*v)))
                .collect()
        } else {
            data.as_chunks::<4>()
                .0
                .iter()
                .map(|v| self.u32(*v))
                .collect()
        })
    }
    fn scalar(&mut self, fields: &[Field], tag: u16) -> Result<Option<u32>> {
        let Some(field) = fields.iter().find(|f| f.tag == tag && f.count == 1) else {
            return Ok(None);
        };
        Ok(self.numbers(field, 1)?.first().copied())
    }
    fn string(&mut self, fields: &[Field], tag: u16) -> Result<Option<String>> {
        let Some(field) = fields.iter().find(|f| f.tag == tag && f.kind == 2) else {
            return Ok(None);
        };
        let bytes = self.data(field, 512)?;
        let value = String::from_utf8_lossy(&bytes)
            .trim_matches('\0')
            .trim()
            .to_string();
        Ok((!value.is_empty()).then_some(value))
    }
    fn coordinate(
        &mut self,
        fields: &[Field],
        tag: u16,
        reference: u16,
        bound: f64,
    ) -> Result<Option<f64>> {
        let Some(field) = fields
            .iter()
            .find(|f| f.tag == tag && f.kind == 5 && f.count == 3)
        else {
            return Ok(None);
        };
        let data = self.data(field, 24)?;
        let mut parts = [0.0; 3];
        for (part, bytes) in parts.iter_mut().zip(data.as_chunks::<8>().0.iter()) {
            let denominator = self.u32(bytes[4..8].try_into().unwrap());
            if denominator == 0 {
                return Ok(None);
            }
            *part = f64::from(self.u32(bytes[..4].try_into().unwrap())) / f64::from(denominator);
        }
        let Some(reference) = self.string(fields, reference)? else {
            return Ok(None);
        };
        let sign = match (bound, reference.as_str()) {
            (90.0, "N") | (180.0, "E") => 1.0,
            (90.0, "S") | (180.0, "W") => -1.0,
            _ => return Ok(None),
        };
        if parts[1] >= 60.0 || parts[2] >= 60.0 {
            return Ok(None);
        }
        let value = sign * (parts[0] + parts[1] / 60.0 + parts[2] / 3600.0);
        Ok((value.is_finite() && value.abs() <= bound).then_some(value))
    }
}

pub fn inspect(path: &Path) -> Result<RawPreviewInfo> {
    inspect_reader(File::open(path)?)
}

fn inspect_reader<R: Read + Seek>(mut reader: R) -> Result<RawPreviewInfo> {
    let length = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let little = match &header[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err("RAW is not a classic TIFF container".into()),
    };
    let mut tiff = Tiff {
        reader: Budget {
            inner: reader,
            read: 8,
        },
        length,
        little,
    };
    if tiff.u16(header[2..4].try_into().unwrap()) != 42 {
        return Err("Unsupported RAW/TIFF variant (including BigTIFF)".into());
    }
    let mut pending = vec![(tiff.u32(header[4..].try_into().unwrap()), Directory::Image)];
    let mut visited = HashSet::new();
    let mut entries_total = 0;
    let mut ranges = Vec::new();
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
    let mut primary = true;
    while let Some((offset, directory)) = pending.pop() {
        if offset == 0 || !visited.insert(offset) {
            continue;
        }
        if visited.len() > MAX_IFDS {
            return Err("Too many RAW directories".into());
        }
        let mut count = [0; 2];
        tiff.at(u64::from(offset), &mut count)?;
        let count = usize::from(tiff.u16(count));
        entries_total += count;
        if entries_total > MAX_ENTRIES {
            return Err("Too many RAW metadata entries".into());
        }
        let mut table = vec![0; count * 12 + 4];
        tiff.at(u64::from(offset) + 2, &mut table)?;
        let fields: Vec<Field> = table[..count * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|bytes| Field {
                tag: tiff.u16(bytes[..2].try_into().unwrap()),
                kind: tiff.u16(bytes[2..4].try_into().unwrap()),
                count: tiff.u32(bytes[4..8].try_into().unwrap()),
                value: bytes[8..12].try_into().unwrap(),
            })
            .collect();
        let next = tiff.u32(table[count * 12..].try_into().unwrap());
        if next != 0 {
            pending.push((next, directory));
        }
        for field in &fields {
            let target = match field.tag {
                0x014a if directory == Directory::Image => Directory::Image,
                0x8769 => Directory::Exif,
                0x8825 => Directory::Gps,
                _ => continue,
            };
            for pointer in tiff.numbers(field, MAX_IFDS)? {
                pending.push((pointer, target));
            }
            if pending.len() > MAX_IFDS * 3 {
                return Err("Too many RAW directory references".into());
            }
        }
        match directory {
            Directory::Image => {
                if primary {
                    details.orientation = tiff
                        .scalar(&fields, 0x0112)?
                        .filter(|v| (1..=8).contains(v))
                        .unwrap_or(1);
                    details.make = tiff.string(&fields, 0x010f)?;
                    details.model = tiff.string(&fields, 0x0110)?;
                    primary = false;
                }
                // CFA/linear RAW strips can themselves contain lossless JPEG sensor data.
                let photometric = tiff.scalar(&fields, 0x0106)?;
                if matches!(photometric, Some(32803 | 34892)) {
                    continue;
                }
                for (offset_tag, length_tag) in [(0x0201, 0x0202), (0x0111, 0x0117)] {
                    if offset_tag == 0x0111 && !matches!(tiff.scalar(&fields, 0x0103)?, Some(6 | 7))
                    {
                        continue;
                    }
                    if let (Some(offset), Some(length)) = (
                        tiff.scalar(&fields, offset_tag)?,
                        tiff.scalar(&fields, length_tag)?,
                    ) {
                        let (offset, length) = (u64::from(offset), u64::from(length));
                        if (4..=MAX_JPEG_BYTES).contains(&length)
                            && tiff.range(offset, length).is_ok()
                        {
                            ranges.push((offset, length));
                        }
                    }
                }
            }
            Directory::Exif => {
                if let Some(value) = tiff.string(&fields, 0x9003)? {
                    details.taken_at = super::capture_date(&value);
                }
            }
            Directory::Gps => {
                details.latitude = tiff.coordinate(&fields, 2, 1, 90.0)?;
                details.longitude = tiff.coordinate(&fields, 4, 3, 180.0)?;
            }
        }
    }
    ranges.sort_unstable();
    ranges.dedup();
    let mut best: Option<EmbeddedJpeg> = None;
    for (offset, length) in ranges {
        tiff.reader.seek(SeekFrom::Start(offset))?;
        let mut decoder = jpeg_decoder::Decoder::new(BufReader::with_capacity(
            4096,
            (&mut tiff.reader).take(length),
        ));
        if decoder.read_info().is_err() {
            continue;
        }
        if let Some(info) = decoder.info() {
            if info.coding_process == jpeg_decoder::CodingProcess::Lossless {
                continue;
            }
            if !matches!(
                info.pixel_format,
                jpeg_decoder::PixelFormat::RGB24 | jpeg_decoder::PixelFormat::L8
            ) {
                continue;
            }
            let candidate = EmbeddedJpeg {
                offset,
                length,
                width: u32::from(info.width),
                height: u32::from(info.height),
            };
            if candidate.width == 0 || candidate.height == 0 {
                continue;
            }
            if best.as_ref().is_none_or(|previous| {
                u64::from(candidate.width) * u64::from(candidate.height)
                    > u64::from(previous.width) * u64::from(previous.height)
            }) {
                best = Some(candidate);
            }
        }
    }
    let jpeg = best.ok_or("В этом RAW не найдено поддерживаемое JPEG-превью. Системное декодирование пока не подключено.")?;
    details.width = jpeg.width;
    details.height = jpeg.height;
    Ok(RawPreviewInfo {
        jpeg,
        details,
        metadata_bytes_read: tiff.reader.read,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::jpeg::JpegEncoder, ImageBuffer, Rgb};
    use std::io::Cursor;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let image = image::DynamicImage::ImageRgb8(ImageBuffer::from_pixel(
            width,
            height,
            Rgb([20, 50, 90]),
        ));
        JpegEncoder::new(&mut bytes).encode_image(&image).unwrap();
        bytes
    }

    // Independent TIFF fixture writer: tables precede externally stored data.
    type TestField = (u16, u16, u32, Vec<u8>);

    fn fixture(little: bool, directories: Vec<Vec<TestField>>) -> Vec<u8> {
        fn n16(little: bool, n: u16) -> Vec<u8> {
            if little {
                n.to_le_bytes().to_vec()
            } else {
                n.to_be_bytes().to_vec()
            }
        }
        fn n32(little: bool, n: u32) -> Vec<u8> {
            if little {
                n.to_le_bytes().to_vec()
            } else {
                n.to_be_bytes().to_vec()
            }
        }
        let tables_size = 8 + directories.iter().map(|d| 6 + d.len() * 12).sum::<usize>();
        let mut bytes = vec![0; tables_size];
        bytes[..2].copy_from_slice(if little { b"II" } else { b"MM" });
        bytes[2..4].copy_from_slice(&n16(little, 42));
        bytes[4..8].copy_from_slice(&n32(little, 8));
        let mut table = 8;
        for (index, fields) in directories.iter().enumerate() {
            bytes[table..table + 2].copy_from_slice(&n16(little, fields.len() as u16));
            let next = table + 6 + 12 * fields.len();
            for (i, (tag, kind, count, data)) in fields.iter().enumerate() {
                let at = table + 2 + i * 12;
                bytes[at..at + 2].copy_from_slice(&n16(little, *tag));
                bytes[at + 2..at + 4].copy_from_slice(&n16(little, *kind));
                bytes[at + 4..at + 8].copy_from_slice(&n32(little, *count));
                if data.len() <= 4 {
                    bytes[at + 8..at + 8 + data.len()].copy_from_slice(data);
                } else {
                    let offset = bytes.len() as u32;
                    bytes[at + 8..at + 12].copy_from_slice(&n32(little, offset));
                    bytes.extend(data);
                }
            }
            if index + 1 < directories.len() {
                bytes[next - 4..next].copy_from_slice(&n32(little, next as u32));
            }
            table = next;
        }
        bytes
    }

    fn scalar(little: bool, tag: u16, n: u32) -> (u16, u16, u32, Vec<u8>) {
        (
            tag,
            4,
            1,
            if little {
                n.to_le_bytes().to_vec()
            } else {
                n.to_be_bytes().to_vec()
            },
        )
    }

    #[test]
    fn selects_largest_jpeg_in_both_byte_orders_and_rejects_cfa_decoy() {
        for little in [true, false] {
            let small = jpeg(32, 16);
            let large = jpeg(160, 90);
            let decoy = jpeg(240, 180);
            // Three directories, each with three fields; JPEG data follows the tables.
            let start = 8 + 3 * (6 + 3 * 12);
            let mut bytes = fixture(
                little,
                vec![
                    vec![
                        scalar(little, 0x0201, start),
                        scalar(little, 0x0202, small.len() as u32),
                        scalar(little, 0x0112, 6),
                    ],
                    vec![
                        scalar(little, 0x0201, start + small.len() as u32),
                        scalar(little, 0x0202, large.len() as u32),
                        scalar(little, 0x0106, 6),
                    ],
                    vec![
                        scalar(
                            little,
                            0x0201,
                            start + small.len() as u32 + large.len() as u32,
                        ),
                        scalar(little, 0x0202, decoy.len() as u32),
                        scalar(little, 0x0106, 32803),
                    ],
                ],
            );
            bytes.extend(&small);
            bytes.extend(&large);
            bytes.extend(&decoy);
            let result = inspect_reader(Cursor::new(bytes)).unwrap();
            assert_eq!((result.jpeg.width, result.jpeg.height), (160, 90));
            assert_eq!(result.details.orientation, 6);
            assert!(result.metadata_bytes_read < METADATA_BUDGET);
        }
    }

    #[test]
    fn follows_subifd_and_reads_camera_datetime_and_gps_without_sensor_payload() {
        let jpg = jpeg(64, 32);
        // Root IFD has six fields, child has two, EXIF one, GPS four.
        let child = 8 + 6 + 6 * 12;
        let exif = child + 6 + 2 * 12;
        let gps = exif + 6 + 12;
        let ascii = |tag, value: &[u8]| (tag, 2, value.len() as u32, value.to_vec());
        let rational = |tag| {
            (
                tag,
                5,
                3,
                [55u32, 1, 45, 1, 30, 1]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect(),
            )
        };
        let mut bytes = fixture(
            true,
            vec![
                vec![
                    scalar(true, 0x014a, child),
                    scalar(true, 0x8769, exif),
                    scalar(true, 0x8825, gps),
                    ascii(0x010f, b"Camera\0"),
                    ascii(0x0110, b"Model A\0"),
                    scalar(true, 0x0112, 1),
                ],
                vec![
                    scalar(true, 0x0201, 0),
                    scalar(true, 0x0202, jpg.len() as u32),
                ],
                vec![ascii(0x9003, b"2023:05:29 10:40:02\0")],
                vec![ascii(1, b"N\0"), rational(2), ascii(3, b"W\0"), rational(4)],
            ],
        );
        let offset = bytes.len() as u32;
        bytes[child as usize + 10..child as usize + 14].copy_from_slice(&offset.to_le_bytes());
        bytes.extend(jpg);
        let result = inspect_reader(Cursor::new(bytes)).unwrap();
        assert_eq!(result.details.make.as_deref(), Some("Camera"));
        assert_eq!(result.details.model.as_deref(), Some("Model A"));
        assert_eq!(
            result.details.taken_at.as_deref(),
            Some("2023-05-29T10:40:02")
        );
        let latitude = result.details.latitude.unwrap();
        assert!((latitude - 55.7583333333).abs() < 0.000001);
        assert!((result.details.longitude.unwrap() + latitude).abs() < 0.000001);
    }

    #[test]
    fn malformed_ranges_counts_cycles_and_non_tiff_are_bounded() {
        assert!(inspect_reader(Cursor::new(b"not a RAW".to_vec())).is_err());
        let mut unsupported = b"II+\0\x08\0\0\0".to_vec();
        unsupported.resize(16, 0);
        assert!(inspect_reader(Cursor::new(unsupported)).is_err());
        for offset in [1, u32::MAX] {
            let bytes = fixture(
                true,
                vec![vec![
                    scalar(true, 0x0201, offset),
                    scalar(true, 0x0202, 1024),
                ]],
            );
            assert!(inspect_reader(Cursor::new(bytes)).is_err());
        }
        let mut cycle = fixture(true, vec![vec![scalar(true, 0x014a, 8)]]);
        cycle[22..26].copy_from_slice(&8u32.to_le_bytes());
        assert!(inspect_reader(Cursor::new(cycle)).is_err());
        let oversized = fixture(
            true,
            vec![vec![(0x010f, 2, u32::MAX, 8u32.to_le_bytes().to_vec())]],
        );
        assert!(inspect_reader(Cursor::new(oversized)).is_err());
        let mut too_many = b"II*\0\x08\0\0\0".to_vec();
        too_many.extend(u16::MAX.to_le_bytes());
        assert!(inspect_reader(Cursor::new(too_many)).is_err());
    }
}
