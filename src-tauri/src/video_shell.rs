//! Read-only Windows property/thumbnail handlers run in a disposable helper process.
use photobase_core::{videos::Details, Result};
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{PROPERTYKEY, SIZE, SYSTEMTIME},
        Graphics::Gdi::*,
        System::{
            Com::{StructuredStorage::*, *},
            Time::FileTimeToSystemTime,
            Variant::PSTF_UTC,
        },
        UI::Shell::{PropertiesSystem::*, *},
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
// Shell parsing names do not accept the verbatim prefix returned by canonicalize.
// Keep the catalog's canonical identity; translate only at the Shell boundary.
pub fn shell_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    }
}
unsafe fn property(store: &IPropertyStore, name: &str) -> Option<PROPVARIANT> {
    let mut key = PROPERTYKEY::default();
    PSGetPropertyKeyFromName(PCWSTR(wide(name).as_ptr()), &mut key).ok()?;
    store.GetValue(&key).ok()
}
unsafe fn number(store: &IPropertyStore, name: &str) -> Option<u64> {
    let mut p = property(store, name)?;
    let result = PropVariantToUInt64(&p).ok().filter(|n| *n > 0);
    let _ = PropVariantClear(&mut p);
    result
}
unsafe fn string(store: &IPropertyStore, name: &str) -> Option<String> {
    let mut p = property(store, name)?;
    let value = PropVariantToStringAlloc(&p);
    let _ = PropVariantClear(&mut p);
    let value = value.ok()?;
    let text = value.to_string().ok();
    CoTaskMemFree(Some(value.0.cast()));
    text.filter(|s| !s.trim().is_empty())
}
unsafe fn date(store: &IPropertyStore, name: &str) -> Option<String> {
    let mut p = property(store, name)?;
    let ft = PropVariantToFileTime(&p, PSTF_UTC);
    let _ = PropVariantClear(&mut p);
    let ft = ft.ok()?;
    let mut time = SYSTEMTIME::default();
    FileTimeToSystemTime(&ft, &mut time).ok()?;
    if time.wYear < 1900 {
        return None;
    }
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    ))
}
unsafe fn poster(path: PCWSTR, output: &Path) -> Result<()> {
    let factory: IShellItemImageFactory = SHCreateItemFromParsingName(path, None)?;
    let bitmap = factory.GetImage(
        SIZE { cx: 512, cy: 512 },
        SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
    )?;
    let render = || -> Result<()> {
        let mut object = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut object as *mut BITMAP).cast()),
        ) == 0
        {
            return Err("Windows did not return a bitmap".into());
        }
        let width = object.bmWidth;
        let height = object.bmHeight.abs();
        if width <= 0 || height <= 0 || width > 4096 || height > 4096 {
            return Err("Unexpected thumbnail dimensions".into());
        }
        let mut data = vec![0u8; (width * height * 4) as usize];
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB.0;
        let dc = GetDC(None);
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(data.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if rows != height {
            return Err("Windows could not read the thumbnail".into());
        }
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for p in data.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        let image =
            image::RgbImage::from_raw(width as u32, height as u32, rgb).ok_or("Invalid bitmap")?;
        image::DynamicImage::ImageRgb8(image)
            .thumbnail(512, 512)
            .save_with_format(output, image::ImageFormat::Jpeg)?;
        Ok(())
    };
    let result = render();
    let _ = DeleteObject(HGDIOBJ(bitmap.0));
    result
}
// Source Reader uses installed Windows decoders. This runs only in the disposable,
// time-limited probe process; never retain a decoded frame or the source file.
unsafe fn poster_from_video(path: PCWSTR, output: &Path) -> Result<()> {
    MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
    let result = (|| -> Result<()> {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or("Media Foundation attributes unavailable")?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(path, &attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(stream, true)?;
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &media_type)?;
        let current = reader.GetCurrentMediaType(stream)?;
        let frame_size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let width = (frame_size >> 32) as u32;
        let height = frame_size as u32;
        let bytes = u64::from(width) * u64::from(height) * 4;
        if width == 0 || height == 0 || bytes > 64 * 1024 * 1024 {
            return Err("Decoded video frame exceeds the 64 MiB limit".into());
        }
        for _ in 0..12 {
            let mut flags = 0u32;
            let mut sample = None;
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut data = std::ptr::null_mut();
            let mut length = 0u32;
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let image = (|| -> Result<image::RgbImage> {
                if data.is_null() || u64::from(length) < bytes {
                    return Err("Decoded video frame is incomplete".into());
                }
                let raw = std::slice::from_raw_parts(data, bytes as usize);
                let mut rgb = Vec::with_capacity((width * height * 3) as usize);
                // MF RGB32 is bottom-up BGRX for this media subtype.
                for row in (0..height as usize).rev() {
                    for pixel in raw[row * width as usize * 4..(row + 1) * width as usize * 4].as_chunks::<4>().0 {
                        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
                    }
                }
                image::RgbImage::from_raw(width, height, rgb).ok_or_else(|| "Invalid decoded video frame".into())
            })();
            buffer.Unlock()?;
            image::DynamicImage::ImageRgb8(image?)
                .thumbnail(512, 512)
                .save_with_format(output, image::ImageFormat::Jpeg)?;
            return Ok(());
        }
        Err("No decodable video frame was returned".into())
    })();
    let _ = MFShutdown();
    result
}
pub fn probe(path: &Path, output: &Path) -> Details {
    // Helper owns its apartment and exits after this one file.
    unsafe {
        if let Err(e) = CoInitializeEx(None, COINIT_MULTITHREADED).ok() {
            return Details {
                issue: Some(e.to_string()),
                ..Default::default()
            };
        }
        let result = read(path, output);
        CoUninitialize();
        result
    }
}
unsafe fn read(source: &Path, output: &Path) -> Details {
    let text = shell_path(source);
    let encoded = wide(&text);
    let path = PCWSTR(encoded.as_ptr());
    let mut d = Details::default();
    match SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(path, None, GPS_DEFAULT) {
        Ok(store) => {
            d.duration_ms = number(&store, "System.Media.Duration").map(|n| n / 10000);
            d.width = number(&store, "System.Video.FrameWidth").and_then(|n| u32::try_from(n).ok());
            d.height =
                number(&store, "System.Video.FrameHeight").and_then(|n| u32::try_from(n).ok());
            d.frame_rate = number(&store, "System.Video.FrameRate").map(|n| n as f64 / 1000.0);
            d.taken_at = date(&store, "System.Photo.DateTaken")
                .or_else(|| date(&store, "System.Media.DateEncoded"));
            d.camera = string(&store, "System.Photo.CameraModel");
            // Keep only real handler output, never manufacture a city from file location.
            d.location = string(&store, "System.GPS.Latitude")
                .zip(string(&store, "System.GPS.Longitude"))
                .map(|(a, b)| format!("{a}, {b}"));
            if d.duration_ms.is_none() {
                d.issue = Some(
                    "Windows не смогла прочитать длительность и метаданные этого ролика.".into(),
                );
            }
        }
        Err(_) => {
            d.issue = Some(
                "Метаданные недоступны: контейнер повреждён или системный обработчик отсутствует."
                    .into(),
            )
        }
    }
    if poster(path, output).is_err()
        && poster_from_video(path, output).is_err()
        && crate::video_native::poster(source, output).is_err()
    {
        d.poster_issue = Some("Постер недоступен: декодер не получил видимый кадр этого видео.".into());
    }
    d
}

pub fn open_system(path: &Path) -> Result<()> {
    unsafe {
        let result = ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide(&shell_path(path)).as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
        if result.0 as isize <= 32 {
            return Err(
                "Не удалось открыть ролик. Выберите приложение для этого формата в Windows.".into(),
            );
        }
    }
    Ok(())
}

pub fn reveal(path: &Path) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| -> Result<()> {
            let encoded = wide(&shell_path(path));
            let mut item = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(encoded.as_ptr()), None::<&IBindCtx>, &mut item, 0, None)?;
            if item.is_null() { return Err("Проводник не нашёл видеофайл.".into()); }
            let folder = ILClone(item);
            if folder.is_null() {
                CoTaskMemFree(Some(item.cast()));
                return Err("Проводник не смог открыть папку видео.".into());
            }
            let selected = ILFindLastID(item);
            let opened = if ILRemoveLastID(Some(folder)).as_bool() {
                SHOpenFolderAndSelectItems(folder, Some(&[selected.cast_const()]), 0)
            } else {
                Err(windows::core::Error::empty())
            };
            CoTaskMemFree(Some(folder.cast()));
            CoTaskMemFree(Some(item.cast()));
            opened?;
            Ok(())
        })();
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_foundation_extracts_a_bounded_real_frame_when_fixture_is_set() {
        let Ok(source) = std::env::var("PHOTO_ROLL_VIDEO_POSTER_TEST_SOURCE") else { return };
        let saved = std::env::var("PHOTO_ROLL_VIDEO_POSTER_TEST_OUTPUT").ok();
        let output = saved.as_ref().map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("photo-roll-mf-poster-{}.jpg", std::process::id())));
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let path = wide(&shell_path(Path::new(&source)));
            let result = poster_from_video(PCWSTR(path.as_ptr()), &output);
            CoUninitialize();
            result.unwrap();
        }
        let image = image::open(&output).unwrap();
        assert!(image.width() <= 512 && image.height() <= 512);
        assert!(image.width() > 32 && image.height() > 32);
        assert!(std::fs::metadata(&output).unwrap().len() < 256 * 1024);
        if saved.is_none() { std::fs::remove_file(output).unwrap(); }
    }
    #[test]
    fn shell_boundary_preserves_unicode_and_unc_identity() {
        assert_eq!(
            shell_path(Path::new(r"\\?\D:\Кино с пробелами\файл.MOV")),
            r"D:\Кино с пробелами\файл.MOV"
        );
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\server\share\ролик.mkv")),
            r"\\server\share\ролик.mkv"
        );
        assert_eq!(shell_path(Path::new(r"D:\Кино\a.mp4")), r"D:\Кино\a.mp4");
    }
}
