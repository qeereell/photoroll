use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
};
use windows::{
    core::PCWSTR,
    Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    },
};
use zip::ZipArchive;

pub const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
pub const EXE: &str = "Photo Roll.exe";
pub const MANIFEST: &str = "distribution-manifest.json";
pub const RUNTIME: &[&str] = &[
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];

const REQUIRED: &[&str] = &[
    EXE,
    "README.txt",
    "LICENSE-Manrope.txt",
    "LICENSE-vc-runtime.txt",
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "face-assets/face_detection_yunet.LICENSE",
    "face-assets/face_detection_yunet_2023mar.onnx",
    "face-assets/face_recognition_sface.LICENSE",
    "face-assets/face_recognition_sface_2021dec.onnx",
    "face-assets/LICENSE-onnxruntime.txt",
    "face-assets/manifest.json",
    "face-assets/onnxruntime.dll",
    "face-assets/onnxruntime_providers_shared.dll",
    "face-assets/ThirdPartyNotices.txt",
    "places/geonames.sqlite",
    "places/LICENSE-GeoNames.txt",
    "places/manifest.json",
    "video-codec/ffmpeg.exe",
    "video-codec/LICENSE-FFmpeg-LGPL-3.0.txt",
    "video-codec/SOURCE.txt",
];
const CODEC_DLLS: &[&str] = &[
    "avcodec",
    "avdevice",
    "avfilter",
    "avformat",
    "avutil",
    "swresample",
    "swscale",
];
const NATIVE_VIDEO_FILES: &[&str] = &[
    "video-native/libmpv-2.dll",
    "video-native/COPYRIGHT-mpv.txt",
    "video-native/LICENSE-mpv-LGPL-2.1.txt",
    "video-native/LICENSE-FFmpeg-LGPL-3.0.txt",
    "video-native/LICENSE-FFmpeg-GPL-3.0.txt",
    "video-native/SOURCE.txt",
];

pub fn allowed(path: &str) -> bool {
    path == MANIFEST || REQUIRED.contains(&path) || NATIVE_VIDEO_FILES.contains(&path) || codec_library(path).is_some()
}

fn codec_library(path: &str) -> Option<&str> {
    let (library, number) = path
        .strip_prefix("video-codec/")?
        .strip_suffix(".dll")?
        .split_once('-')?;
    (CODEC_DLLS.contains(&library)
        && (1..=4).contains(&number.len())
        && number.bytes().all(|c| c.is_ascii_digit()))
    .then_some(library)
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    total_bytes: u64,
    files: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    path: String,
    bytes: u64,
    sha256: String,
}

pub fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid Photo Roll distribution",
    )
}

pub fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub fn hash(reader: impl Read) -> io::Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut io::BufReader::new(reader), &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

pub fn write_synced(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(data)?;
    file.sync_all()
}

pub fn copy_synced(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    fs::OpenOptions::new().write(true).open(to)?.sync_all()
}

fn executable_version(path: &Path) -> io::Result<String> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let path = PCWSTR(path.as_ptr());
    let size = unsafe { GetFileVersionInfoSizeW(path, None) };
    if size == 0 || size > 1024 * 1024 {
        return Err(invalid());
    }
    let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
    let mut pointer = std::ptr::null_mut();
    let mut length = 0;
    let result = unsafe {
        GetFileVersionInfoW(path, None, size, buffer.as_mut_ptr().cast()).map_err(|_| invalid())?;
        VerQueryValueW(
            buffer.as_ptr().cast(),
            windows::core::w!("\\"),
            &mut pointer,
            &mut length,
        )
    };
    if !result.as_bool()
        || pointer.is_null()
        || (length as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
    {
        return Err(invalid());
    }
    let info = unsafe { pointer.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if info.dwSignature != 0xfeef04bd || info.dwFileVersionLS & 0xffff != 0 {
        return Err(invalid());
    }
    Ok(format!(
        "{}.{}.{}",
        info.dwFileVersionMS >> 16,
        info.dwFileVersionMS & 0xffff,
        info.dwFileVersionLS >> 16
    ))
}

pub fn unpack(archive: &Path, dest: &Path, version: &str) -> io::Result<Vec<String>> {
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    if zip.len() > 64 {
        return Err(invalid());
    }
    let mut files = HashMap::new();
    for index in 0..zip.len() {
        let file = zip.by_index(index)?;
        let name = file.name();
        if file.is_dir() {
            if ![
                "Photo Roll/",
                "Photo Roll/face-assets/",
                "Photo Roll/places/",
                "Photo Roll/video-codec/",
                "Photo Roll/video-native/",
            ]
            .contains(&name)
            {
                return Err(invalid());
            }
            continue;
        }
        let relative = name.strip_prefix("Photo Roll/").ok_or_else(invalid)?;
        if !allowed(relative)
            || file.is_symlink()
            || files
                .insert(relative.to_owned(), (index, file.size()))
                .is_some()
        {
            return Err(invalid());
        }
    }

    let &(index, size) = files.get(MANIFEST).ok_or_else(invalid)?;
    if size > 64 * 1024 {
        return Err(invalid());
    }
    let mut manifest = Vec::new();
    zip.by_index(index)?
        .take(size + 1)
        .read_to_end(&mut manifest)?;
    if manifest.len() as u64 != size {
        return Err(invalid());
    }
    let parsed: Manifest =
        serde_json::from_slice(manifest.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&manifest))
            .map_err(|_| invalid())?;
    if parsed.version != version
        || parsed.files.len() + 1 != files.len()
        || parsed.total_bytes > MAX_UNPACKED
    {
        return Err(invalid());
    }

    let mut remaining = files.clone();
    remaining.remove(MANIFEST);
    let mut total = 0u64;
    let mut entries = Vec::new();
    for entry in parsed.files {
        let path = entry.path.replace('\\', "/");
        let (index, size) = remaining.remove(&path).ok_or_else(invalid)?;
        total = total.checked_add(size).ok_or_else(invalid)?;
        if size == 0 || size != entry.bytes || total > parsed.total_bytes || !digest(&entry.sha256)
        {
            return Err(invalid());
        }
        entries.push((path, index, size, entry.sha256));
    }
    let native_count = NATIVE_VIDEO_FILES.iter().filter(|path| files.contains_key(**path)).count();
    if total != parsed.total_bytes
        || !REQUIRED.iter().all(|path| files.contains_key(*path))
        || (native_count != 0 && native_count != NATIVE_VIDEO_FILES.len())
        || !CODEC_DLLS.iter().all(|library| {
            files
                .keys()
                .filter(|path| codec_library(path) == Some(*library))
                .count()
                == 1
        })
    {
        return Err(invalid());
    }

    let mut paths = Vec::new();
    for (path, index, size, expected) in entries {
        let output = dest.join(&path);
        fs::create_dir_all(output.parent().unwrap())?;
        let mut file = File::create_new(&output)?;
        if io::copy(&mut zip.by_index(index)?.take(size + 1), &mut file)? != size {
            return Err(invalid());
        }
        file.sync_all()?;
        if hash(File::open(&output)?)? != expected {
            return Err(invalid());
        }
        paths.push(path);
    }
    if executable_version(&dest.join(EXE))? != version {
        return Err(invalid());
    }
    write_synced(&dest.join(MANIFEST), &manifest)?;
    paths.push(MANIFEST.to_owned());
    // Keep the normal entry point available and change its image only after the dependencies.
    paths.sort_by_key(|path| path == EXE);
    Ok(paths)
}
