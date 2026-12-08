//! Bundled LGPL FFmpeg fallback. The playback response is fragmented MP4 over loopback.
use photobase_core::{videos::Video, Result};
use std::{io::{Read, Write}, net::TcpListener, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

fn executable() -> Result<PathBuf> {
    let path = std::env::current_exe()?.parent().ok_or("Application directory unavailable")?.join("video-codec/ffmpeg.exe");
    if !path.is_file() { return Err("В поставке отсутствует видеодекодер Photo Roll.".into()); }
    Ok(path)
}

fn run(args: &[&std::ffi::OsStr], timeout: Duration, cancelled: &AtomicBool) -> Result<()> {
    let mut command = Command::new(executable()?);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)] { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    let mut child = command.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? { return if status.success() { Ok(()) } else { Err("Не удалось декодировать видеокадры или звук.".into()) }; }
        if cancelled.load(Ordering::Relaxed) || start.elapsed() > timeout {
            let _ = child.kill(); let _ = child.wait();
            return Err(if cancelled.load(Ordering::Relaxed) { "Обработка видео отменена." } else { "Превышено время обработки видео." }.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn visible_frame(path: &Path) -> bool {
    let Ok(reader) = image::ImageReader::open(path) else { return false };
    let Ok(reader) = reader.with_guessed_format() else { return false };
    let Ok(image) = reader.decode() else { return false };
    let rgb = image.to_rgb8();
    if rgb.width() < 32 || rgb.height() < 32 { return false; }
    let mut low = 255u8; let mut high = 0u8;
    for p in rgb.pixels().step_by(97) {
        let l = ((u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2])) / 3) as u8;
        low = low.min(l); high = high.max(l);
    }
    high > 12 && high.saturating_sub(low) > 8
}

pub fn poster(source: &Path, output: &Path) -> Result<()> {
    let cancel = AtomicBool::new(false);
    for second in [1, 3, 0] {
        let seek = second.to_string();
        let args: Vec<&std::ffi::OsStr> = vec!["-hide_banner".as_ref(), "-loglevel".as_ref(), "error".as_ref(), "-y".as_ref(), "-ss".as_ref(), seek.as_ref(), "-i".as_ref(), source.as_os_str(), "-map".as_ref(), "0:v:0".as_ref(), "-frames:v".as_ref(), "1".as_ref(), "-vf".as_ref(), "scale=w=512:h=512:force_original_aspect_ratio=decrease".as_ref(), "-q:v".as_ref(), "3".as_ref(), "-f".as_ref(), "image2".as_ref(), output.as_os_str()];
        if run(&args, Duration::from_secs(8), &cancel).is_ok() && visible_frame(output) { return Ok(()); }
        let _ = std::fs::remove_file(output);
    }
    Err("Постер недоступен: видеодекодер не получил видимый кадр.".into())
}

/// Starts a one-use localhost server. No transcoded file is staged or retained.
/// The returned URL is usable before FFmpeg has processed the entire source.
pub fn playback(source: Video, start_seconds: f64, cancelled: Arc<AtomicBool>, on_done: impl FnOnce() + Send + 'static) -> Result<String> {
    if cancelled.load(Ordering::Relaxed) { return Err("Обработка видео отменена.".into()); }
    if source.details.as_ref().and_then(|d| d.duration_ms).is_some_and(|ms| ms > 600_000) {
        return Err("Встроенный просмотр ограничен роликами до 10 минут.".into());
    }
    if !start_seconds.is_finite() || !(0.0..600.0).contains(&start_seconds) { return Err("Недопустимая позиция видео.".into()); }
    let ffmpeg = executable()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let token = format!("{:x}{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos());
    let url = format!("http://127.0.0.1:{port}/{token}.mp4");
    std::thread::spawn(move || {
        let result = stream_once(listener, &token, &ffmpeg, &source, start_seconds, cancelled);
        if let Ok(log_path) = std::env::var("PHOTO_ROLL_VIDEO_STREAM_LOG") {
            if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(log_path) {
                let _ = writeln!(log, "{}: {:?}", start_seconds, result.as_ref().err());
            }
        }
        on_done();
    });
    Ok(url)
}

fn stream_once(listener: TcpListener, token: &str, ffmpeg: &Path, source: &Video, start_seconds: f64, cancelled: Arc<AtomicBool>) -> Result<()> {
    let start = Instant::now();
    let mut stream = loop {
        if cancelled.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(15) { return Err("Подключение к видеопотоку отменено.".into()); }
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.into()),
        }
    };
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    // SourceBuffer applies backpressure while WebView2 parses MP4 fragments.
    // A short socket timeout truncates the chunked response on longer seeks.
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut request = [0u8; 2048];
    let len = stream.read(&mut request)?;
    if !String::from_utf8_lossy(&request[..len]).starts_with(&format!("GET /{token}.mp4 ")) { return Err("Недопустимый запрос видеопотока.".into()); }
    photobase_core::videos::verify(source)?;
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-ss", &start_seconds.to_string(), "-i"]).arg(&source.path)
        .args(["-map", "0:v:0", "-map", "0:a:0?", "-t", "600", "-vf", "scale=w=1280:h=720:force_original_aspect_ratio=decrease,fps=30,format=yuv420p", "-c:v", "libopenh264", "-g", "15", "-b:v", "2500k", "-c:a", "aac", "-b:a", "128k", "-movflags", "+empty_moov+frag_keyframe+default_base_moof", "-frag_duration", "500000", "-f", "mp4", "pipe:1"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)] { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    let mut child = command.spawn()?;
    let mut output = child.stdout.take().ok_or("FFmpeg output unavailable")?;
    let child = Arc::new(Mutex::new(child));
    let watched = child.clone();
    let watch_cancel = cancelled.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let Ok(mut process) = watched.lock() else { break };
            if process.try_wait().ok().flatten().is_some() { break; }
            if watch_cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(900) { let _ = process.kill(); break; }
        }
    });
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n")?;
    let mut bytes = 0u64;
    let mut buffer = [0u8; 65536];
    let result = (|| -> Result<()> {
        loop {
            if cancelled.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(900) { return Err("Обработка видео отменена или превысила 15 минут.".into()); }
            let read = output.read(&mut buffer)?;
            if read == 0 { break; }
            bytes += read as u64;
            if bytes > 536_870_912 { return Err("Видео превышает лимит потока 512 МБ.".into()); }
            write!(stream, "{read:X}\r\n")?;
            stream.write_all(&buffer[..read])?;
            stream.write_all(b"\r\n")?;
        }
        stream.write_all(b"0\r\n\r\n")?;
        Ok(())
    })();
    let mut child = child.lock().map_err(|_| "FFmpeg process lock unavailable")?;
    if result.is_err() { let _ = child.kill(); }
    let status = child.wait()?;
    photobase_core::videos::verify(source)?;
    result?;
    if !status.success() || bytes < 1024 { return Err("Не удалось декодировать видеокадры или звук.".into()); }
    Ok(())
}
