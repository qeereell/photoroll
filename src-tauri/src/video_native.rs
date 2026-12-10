use crate::{error, LibraryState};
use libloading::os::windows::Library;
use photobase_core::videos as catalog;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{State, WebviewWindow};
use windows::{
    core::w,
    Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetClientRect, SetWindowPos, ShowWindow, HWND_TOP,
            SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
            WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
        },
    },
};

const FORMAT_DOUBLE: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const LOAD_LIBRARY_SEARCH_SAFE_DIRS: u32 = 0x100 | 0x800;

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

type Handle = *mut c_void;

struct Mpv {
    _library: Library,
    handle: Handle,
    destroy: unsafe extern "C" fn(Handle),
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    number: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    command: unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *const Event,
}

impl Mpv {
    fn open(path: &Path) -> Result<Self, String> {
        // Load dependencies only from the chosen DLL directory and Windows System32.
        unsafe {
            let library =
                Library::load_with_flags(path, LOAD_LIBRARY_SEARCH_SAFE_DIRS).map_err(error)?;
            let create = *library
                .get::<unsafe extern "C" fn() -> Handle>(b"mpv_create\0")
                .map_err(error)?;
            let mut mpv = Self {
                handle: ptr::null_mut(),
                destroy: *library.get(b"mpv_terminate_destroy\0").map_err(error)?,
                initialize: *library.get(b"mpv_initialize\0").map_err(error)?,
                option: *library.get(b"mpv_set_option_string\0").map_err(error)?,
                set: *library.get(b"mpv_set_property_string\0").map_err(error)?,
                number: *library.get(b"mpv_get_property\0").map_err(error)?,
                string: *library.get(b"mpv_get_property_string\0").map_err(error)?,
                free: *library.get(b"mpv_free\0").map_err(error)?,
                command: *library.get(b"mpv_command\0").map_err(error)?,
                wait: *library.get(b"mpv_wait_event\0").map_err(error)?,
                _library: library,
            };
            mpv.handle = create();
            if mpv.handle.is_null() {
                return Err("Не удалось создать плеер libmpv".into());
            }
            Ok(mpv)
        }
    }

    fn start(&self, host: usize, source: &Path, cache: &Path, volume: f64) -> Result<(), String> {
        let host_id = host.to_string();
        let volume = (volume * 100.0).to_string();
        for (name, value) in [
            (c"wid", host_id.as_str()),
            (c"volume", volume.as_str()),
            (c"config", "no"),
            (c"load-scripts", "no"),
            (c"ytdl", "no"),
            (c"autoload-files", "no"),
            (c"access-references", "no"),
            (c"osc", "no"),
            (c"input-default-bindings", "no"),
            (c"input-vo-keyboard", "no"),
            (c"input-cursor", "no"),
            (c"keep-open", "yes"),
            (c"vo", "gpu-next"),
            (c"gpu-context", "d3d11"),
            (c"hwdec", "d3d11va"),
            (c"target-colorspace-hint", "auto"),
        ] {
            self.option(name, value)?;
        }
        if std::env::args_os().any(|arg| arg == "--background-check") {
            Self::check(
                unsafe { (self.option)(self.handle, c"ao".as_ptr(), c"null".as_ptr()) },
                "ao",
            )?;
        }
        if std::fs::create_dir_all(cache).is_ok() {
            let cache = CString::new(cache.to_string_lossy().as_bytes()).map_err(error)?;
            let _ = unsafe {
                (self.option)(
                    self.handle,
                    c"gpu-shader-cache-dir".as_ptr(),
                    cache.as_ptr(),
                )
            };
        } else {
            let _ =
                unsafe { (self.option)(self.handle, c"gpu-shader-cache".as_ptr(), c"no".as_ptr()) };
        }
        self.load(source)
    }

    fn option(&self, name: &CStr, value: &str) -> Result<(), String> {
        let value = CString::new(value).map_err(error)?;
        Self::check(
            unsafe { (self.option)(self.handle, name.as_ptr(), value.as_ptr()) },
            &name.to_string_lossy(),
        )
    }

    fn load(&self, source: &Path) -> Result<(), String> {
        Self::check(unsafe { (self.initialize)(self.handle) }, "initialize")?;
        // Prefixing with file:// forces local file access and avoids protocol autodetection.
        let source = CString::new(format!("file://{}", source.to_string_lossy())).map_err(error)?;
        self.run(&[c"loadfile", &source, c"replace"])
    }

    fn check(code: c_int, operation: &str) -> Result<(), String> {
        if code < 0 {
            Err(format!("libmpv: {operation} ({code})"))
        } else {
            Ok(())
        }
    }

    fn run(&self, args: &[&CStr]) -> Result<(), String> {
        let args: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ptr())
            .chain([ptr::null()])
            .collect();
        Self::check(
            unsafe { (self.command)(self.handle, args.as_ptr()) },
            "command",
        )
    }

    fn set(&self, name: &CStr, value: &CStr) -> Result<(), String> {
        Self::check(
            unsafe { (self.set)(self.handle, name.as_ptr(), value.as_ptr()) },
            &name.to_string_lossy(),
        )
    }

    fn number(&self, name: &CStr) -> Option<f64> {
        let mut value: f64 = 0.0;
        let result = unsafe {
            (self.number)(
                self.handle,
                name.as_ptr(),
                FORMAT_DOUBLE,
                (&mut value as *mut f64).cast(),
            )
        };
        (result >= 0 && value.is_finite()).then_some(value)
    }

    fn string(&self, name: &CStr) -> Option<String> {
        let value = unsafe { (self.string)(self.handle, name.as_ptr()) };
        if value.is_null() {
            return None;
        }
        let string = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        unsafe { (self.free)(value.cast()) };
        Some(string)
    }
}

fn library_path() -> std::io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name("video-native")
        .join("libmpv-2.dll"))
}

// The probe process is already bounded by the parent. libmpv writes a single
// software-decoded frame without an audio device or player window.
pub fn poster(source: &Path, output: &Path) -> Result<(), String> {
    let directory = output.with_extension("frames");
    let frame = directory.join("00000001.jpg");
    std::fs::create_dir(&directory).map_err(error)?;
    let library = library_path().map_err(error)?;
    for second in ["1", "3", "0"] {
        let result = (|| -> Result<(), String> {
            let mpv = Mpv::open(&library)?;
            for (name, value) in [
                (c"config", "no"),
                (c"load-scripts", "no"),
                (c"ytdl", "no"),
                (c"autoload-files", "no"),
                (c"access-references", "no"),
                (c"audio", "no"),
                (c"sub", "no"),
                (c"vo", "image"),
                (c"vo-image-format", "jpg"),
                (c"vo-image-outdir", &directory.to_string_lossy()),
                (c"vf", "lavfi=[scale=512:512:force_original_aspect_ratio=decrease]"),
                (c"frames", "1"),
                (c"start", second),
                (c"untimed", "yes"),
            ] {
                mpv.option(name, value)?;
            }
            mpv.load(source)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let event = unsafe { &*(mpv.wait)(mpv.handle, 0.1) };
                if event.id == EVENT_END_FILE {
                    return Ok(());
                }
            }
            Err("Истекло время ожидания кадра libmpv".into())
        })();
        if result.is_ok() && visible_poster(&frame) {
            return std::fs::rename(&frame, output).map_err(error);
        }
        let _ = std::fs::remove_file(&frame);
    }
    Err("libmpv не получил видимый кадр".into())
}

fn visible_poster(path: &Path) -> bool {
    let Ok(image) = image::open(path) else { return false };
    let rgb = image.to_rgb8();
    if rgb.width() < 32 || rgb.height() < 32 {
        return false;
    }
    let mut low = 255;
    let mut high = 0;
    for pixel in rgb.pixels().step_by(97) {
        let brightness = ((u16::from(pixel[0]) + u16::from(pixel[1]) + u16::from(pixel[2])) / 3) as u8;
        low = low.min(brightness);
        high = high.max(brightness);
    }
    high > 12 && high.saturating_sub(low) > 8
}

impl Drop for Mpv {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy)(self.handle) };
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    ready: bool,
    playing: bool,
    position: f64,
    duration: f64,
    width: f64,
    height: f64,
    fps: Option<f64>,
    output_fps: Option<f64>,
    dropped: Option<f64>,
    decoder_dropped: Option<f64>,
    hardware_decoder: Option<String>,
    input_format: Option<String>,
    input_transfer: Option<String>,
    output_format: Option<String>,
    output_transfer: Option<String>,
    volume: Option<f64>,
    first_frame_ms: Option<u64>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum Control {
    Toggle,
    Seek(f64),
    Volume(f64),
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
pub struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct Session {
    key: String,
    host: usize,
    host_alive: Arc<AtomicBool>,
    snapshot: Arc<Mutex<Snapshot>>,
    controls: mpsc::Sender<Control>,
    bounds: Option<Bounds>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.host_alive.load(Ordering::Relaxed) {
            unsafe {
                let _ = ShowWindow(hwnd(self.host), SW_HIDE);
            }
        }
    }
}

#[derive(Default)]
pub struct NativeVideo(Mutex<Option<Session>>);

fn hwnd(handle: usize) -> HWND {
    HWND(handle as *mut c_void)
}

fn run(
    source: &Path,
    library: &Path,
    cache: &Path,
    host: usize,
    volume: f64,
    controls: mpsc::Receiver<Control>,
    state: &Mutex<Snapshot>,
) -> Result<(), String> {
    let start = Instant::now();
    let mpv = Mpv::open(library)?;
    mpv.start(host, source, cache, volume)?;
    let mut snapshot = Snapshot::default();
    let mut last_update = Instant::now();
    loop {
        match controls.try_recv() {
            Ok(Control::Toggle) if mpv.string(c"eof-reached").as_deref() == Some("yes") => {
                mpv.run(&[c"seek", c"0", c"absolute+exact"])?;
                mpv.set(c"pause", c"no")?;
            }
            Ok(Control::Toggle) => mpv.run(&[c"cycle", c"pause"])?,
            Ok(Control::Seek(seconds)) => {
                let seconds = CString::new(
                    seconds
                        .clamp(0.0, (snapshot.duration - 0.05).max(0.0))
                        .to_string(),
                )
                .map_err(error)?;
                let _ = mpv.run(&[c"seek", &seconds, c"absolute+exact"]);
            }
            Ok(Control::Volume(volume)) => {
                let volume =
                    CString::new((volume.clamp(0.0, 1.0) * 100.0).to_string()).map_err(error)?;
                mpv.set(c"volume", &volume)?;
            }
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Err(mpsc::TryRecvError::Empty) => (),
        }
        let event = unsafe { &*(mpv.wait)(mpv.handle, 0.02) };
        if event.id == EVENT_END_FILE && !event.data.is_null() {
            let end = unsafe { &*event.data.cast::<EndFile>() };
            if end.error < 0 || !snapshot.ready {
                return Err(format!(
                    "libmpv: поток завершился ({}, {})",
                    end.reason, end.error
                ));
            }
        }
        if event.id == EVENT_PLAYBACK_RESTART && !snapshot.ready {
            snapshot.width = mpv.number(c"width").unwrap_or(0.0);
            snapshot.height = mpv.number(c"height").unwrap_or(0.0);
            if snapshot.width == 0.0 || snapshot.height == 0.0 {
                return Err("libmpv не выдал видеокадры".into());
            }
            snapshot.ready = true;
            snapshot.first_frame_ms = Some(start.elapsed().as_millis() as u64);
            snapshot.fps = mpv.number(c"container-fps");
            snapshot.hardware_decoder = mpv.string(c"hwdec-current");
            snapshot.input_format = mpv.string(c"video-params/pixelformat");
            snapshot.input_transfer = mpv.string(c"video-params/gamma");
        }
        if !snapshot.ready && start.elapsed() > Duration::from_secs(8) {
            return Err("libmpv не успел открыть видео".into());
        }
        if snapshot.ready && last_update.elapsed() >= Duration::from_millis(80) {
            snapshot.playing = mpv.string(c"pause").as_deref() == Some("no")
                && mpv.string(c"eof-reached").as_deref() != Some("yes");
            snapshot.position = mpv.number(c"time-pos").unwrap_or(snapshot.position);
            snapshot.duration = mpv.number(c"duration").unwrap_or(snapshot.duration);
            snapshot.output_fps = mpv.number(c"estimated-vf-fps");
            snapshot.dropped = mpv.number(c"frame-drop-count");
            snapshot.decoder_dropped = mpv.number(c"decoder-frame-drop-count");
            snapshot.output_format = mpv.string(c"video-target-params/pixelformat");
            snapshot.output_transfer = mpv.string(c"video-target-params/gamma");
            snapshot.volume = mpv.number(c"volume");
            *state.lock().map_err(error)? = snapshot.clone();
            last_update = Instant::now();
        }
    }
}

#[tauri::command]
pub fn video_native_start(
    window: WebviewWindow,
    app: LibraryState<'_>,
    engine: State<'_, NativeVideo>,
    id: i64,
    key: String,
    volume: f64,
    bounds: Option<Bounds>,
) -> Result<(), String> {
    let library = library_path().map_err(error)?;
    if !library.is_file() || !volume.is_finite() {
        return Err("Видеодвижок libmpv недоступен".into());
    }
    let video = catalog::get(&app.database, id).map_err(error)?;
    catalog::verify(&video).map_err(error)?;
    let cache = app.database.with_file_name("video-shaders");
    let parent = hwnd(window.hwnd().map_err(error)?.0 as usize);
    let rect = valid_bounds(parent, bounds)?.unwrap_or(Bounds {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    });
    let mut slot = engine.0.lock().map_err(error)?;
    let host = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            w!("STATIC"),
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            Some(parent),
            None,
            None,
            None,
        )
    }
    .map_err(error)?
    .0 as usize;
    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let worker_state = snapshot.clone();
    let host_alive = Arc::new(AtomicBool::new(true));
    let worker_host = host_alive.clone();
    let (send, receive) = mpsc::channel();
    let main_window = window.clone();
    let worker = std::thread::Builder::new()
        .name("photo-roll-libmpv".into())
        .spawn(move || {
            if let Err(message) = run(
                &video.path,
                &library,
                &cache,
                host,
                volume.clamp(0.0, 1.0),
                receive,
                &worker_state,
            ) {
                if let Ok(mut state) = worker_state.lock() {
                    state.error = Some(message);
                }
            }
            let _ = main_window.run_on_main_thread(move || {
                worker_host.store(false, Ordering::Relaxed);
                unsafe {
                    let _ = DestroyWindow(hwnd(host));
                }
            });
        });
    if let Err(failure) = worker {
        unsafe {
            let _ = DestroyWindow(hwnd(host));
        }
        return Err(error(failure));
    }
    *slot = Some(Session {
        key,
        host,
        host_alive,
        snapshot,
        controls: send,
        bounds: None,
    });
    Ok(())
}

#[tauri::command]
pub fn video_native_status(
    engine: State<'_, NativeVideo>,
    key: String,
) -> Result<Snapshot, String> {
    let slot = engine.0.lock().map_err(error)?;
    let session = slot
        .as_ref()
        .filter(|active| active.key == key)
        .ok_or("Сеанс видео завершён")?;
    let snapshot = session.snapshot.lock().map_err(error)?.clone();
    Ok(snapshot)
}

#[tauri::command]
pub fn video_native_bounds(
    window: WebviewWindow,
    engine: State<'_, NativeVideo>,
    key: String,
    bounds: Option<Bounds>,
) -> Result<(), String> {
    let mut slot = engine.0.lock().map_err(error)?;
    let Some(session) = slot.as_mut().filter(|active| active.key == key) else {
        return Ok(());
    };
    if !session.host_alive.load(Ordering::Relaxed) {
        return Ok(());
    }
    let host = hwnd(session.host);
    let parent = hwnd(window.hwnd().map_err(error)?.0 as usize);
    let bounds = valid_bounds(parent, bounds)?;
    if session.bounds == bounds {
        return Ok(());
    }
    if let Some(b) = bounds {
        unsafe {
            SetWindowPos(
                host,
                Some(HWND_TOP),
                b.x,
                b.y,
                b.width,
                b.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
        .map_err(error)?;
    } else {
        unsafe {
            let _ = ShowWindow(host, SW_HIDE);
        }
    }
    session.bounds = bounds;
    Ok(())
}

fn valid_bounds(parent: HWND, bounds: Option<Bounds>) -> Result<Option<Bounds>, String> {
    let mut client = RECT::default();
    unsafe { GetClientRect(parent, &mut client) }.map_err(error)?;
    Ok(bounds.filter(|b| {
        b.x >= 0
            && b.y >= 0
            && b.width > 0
            && b.height > 0
            && b.x.saturating_add(b.width) <= client.right
            && b.y.saturating_add(b.height) <= client.bottom
    }))
}

#[tauri::command]
pub fn video_native_control(
    engine: State<'_, NativeVideo>,
    key: String,
    control: Control,
) -> Result<(), String> {
    let slot = engine.0.lock().map_err(error)?;
    let session = slot
        .as_ref()
        .filter(|active| active.key == key)
        .ok_or("Сеанс видео завершён")?;
    match control {
        Control::Volume(value) | Control::Seek(value) if !value.is_finite() => {
            Err("Некорректное значение".into())
        }
        _ => session.controls.send(control).map_err(error),
    }
}

#[tauri::command]
pub fn video_native_stop(engine: State<'_, NativeVideo>, key: String) {
    if let Ok(mut slot) = engine.0.lock() {
        if slot.as_ref().is_some_and(|active| active.key == key) {
            *slot = None;
        }
    }
}
