use crate::update_package::{self as package, EXE, RUNTIME};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{self, Child, Command},
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};
use tokio::sync::Mutex;
use windows::{
    core::PCWSTR,
    Win32::Foundation::{CloseHandle, WAIT_OBJECT_0},
    Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
};

const STAGE: &str = ".photo-roll-update";
const WORKER: &str = "installer/apply.exe";
const PLAN: &str = "pending.json";
const CHANGING: &str = "applying";
const WORKER_READY: &str = "installer-ready";
const APP_READY: &str = "app-ready";
const OUTCOME: &str = "outcome";
const BOOT: &str = "PHOTO_ROLL_UPDATE_BOOT";

#[derive(Serialize, Deserialize)]
struct Plan {
    version: String,
    parent_pid: u32,
    args: Vec<Vec<u16>>,
    cwd: Vec<u16>,
    changes: Vec<Change>,
}

#[derive(Serialize, Deserialize)]
struct Change {
    path: String,
    original: bool,
}

pub struct Installation {
    pub exe: PathBuf,
    pub root: PathBuf,
    pub pending_boot: bool,
    pub busy: Mutex<()>,
    _instance: File,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().collect()
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn check_kind(path: &Path, directory: bool) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(info)
            if info.file_attributes() & 0x400 == 0
                && if directory {
                    info.is_dir()
                } else {
                    info.is_file()
                } =>
        {
            Ok(true)
        }
        Ok(_) => Err(package::invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

pub fn lock_library(data: &Path) -> io::Result<File> {
    let lock = lock_file(&data.join(".photo-roll-instance"))?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

fn lock_paths(root: &Path) -> io::Result<(File, File)> {
    let locks = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("Photo Roll locks");
    fs::create_dir_all(&locks)?;
    let root_key = root.as_os_str().to_string_lossy().to_lowercase();
    let hash = package::hash(root_key.as_bytes())?;
    Ok((
        lock_file(&locks.join(format!("{hash}.instance")))?,
        lock_file(&locks.join(format!("{hash}.transaction")))?,
    ))
}

fn read_plan(stage: &Path) -> io::Result<Plan> {
    let plan: Plan =
        serde_json::from_slice(&fs::read(stage.join(PLAN))?).map_err(io::Error::other)?;
    let mut seen = std::collections::HashSet::new();
    if plan
        .changes
        .last()
        .is_none_or(|change| change.path != EXE || !change.original)
        || !plan
            .changes
            .iter()
            .all(|change| package::allowed(&change.path) && seen.insert(&change.path))
    {
        return Err(package::invalid());
    }
    Ok(plan)
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let from: Vec<_> = wide(from.as_os_str()).into_iter().chain([0]).collect();
    let to: Vec<_> = wide(to.as_os_str()).into_iter().chain([0]).collect();
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(io::Error::other)
}

fn worker_command(stage: &Path, mode: &str) -> io::Result<Child> {
    let installer = stage.join("installer");
    if !check_kind(&installer, true)? || !check_kind(&stage.join(WORKER), false)? {
        return Err(package::invalid());
    }
    Command::new(stage.join(WORKER))
        .arg(mode)
        .current_dir(installer)
        .creation_flags(0x0800_0000)
        .spawn()
}

pub fn enter(version: &str) -> io::Result<Option<Installation>> {
    let exe = env::current_exe()?.canonicalize()?;
    let root = exe.parent().ok_or_else(package::invalid)?.to_path_buf();
    let (instance, transaction) = lock_paths(&root)?;
    if instance.try_lock().is_err() {
        return Ok(None);
    }

    let stage = root.join(STAGE);
    let mut pending_boot = false;
    if check_kind(&stage, true)? && check_kind(&stage.join(PLAN), false)? {
        if transaction.try_lock().is_ok() {
            // Previous helper died. A fresh copy will use the journal to restore the complete kit.
            drop(transaction);
            drop(instance);
            worker_command(&stage, "--recover-update")?;
            return Ok(None);
        }
        let boot = env::var_os(BOOT);
        let plan = read_plan(&stage)?;
        pending_boot = boot.as_deref() == Some(OsStr::new("1"))
            && version == plan.version
            && exists(&stage.join(CHANGING));
        if !pending_boot {
            return Ok(None);
        }
    }
    Ok(Some(Installation {
        exe,
        root,
        pending_boot,
        busy: Mutex::new(()),
        _instance: instance,
    }))
}

pub fn supported(exe: &Path) -> bool {
    exe.file_name() == Some(OsStr::new(EXE))
}

pub struct Preparation {
    pub stage: PathBuf,
    _transaction: File,
}

impl Drop for Preparation {
    fn drop(&mut self) {
        if !exists(&self.stage.join(PLAN)) {
            let _ = fs::remove_dir_all(self.stage.join("kit"));
        }
    }
}

pub fn prepare(root: &Path) -> io::Result<Preparation> {
    let (_, transaction) = lock_paths(root)?;
    transaction.try_lock().map_err(io::Error::from)?;
    let stage = root.join(STAGE);
    if check_kind(&stage, true)? && exists(&stage.join(PLAN)) {
        return Err(io::Error::other("Photo Roll update already pending"));
    }
    fs::create_dir_all(&stage)?;
    let work = stage.join("kit");
    if check_kind(&work, true)? {
        fs::remove_dir_all(&work)?;
    }
    fs::create_dir(&work)?;
    Ok(Preparation {
        stage,
        _transaction: transaction,
    })
}

fn target(root: &Path, path: &str) -> io::Result<PathBuf> {
    if let Some((parent, _)) = path.split_once('/') {
        let directory = root.join(parent);
        if !check_kind(&directory, true)? {
            fs::create_dir(&directory)?;
        }
    }
    Ok(root.join(path))
}

pub fn handoff(
    installation: &Installation,
    preparation: Preparation,
    paths: Vec<String>,
    version: String,
) -> io::Result<()> {
    let stage = &preparation.stage;
    let kit = stage.join("kit");
    let installer = stage.join("installer");
    if check_kind(&installer, true)? {
        fs::remove_dir_all(&installer)?;
    }
    fs::create_dir(&installer)?;
    package::copy_synced(&installation.exe, &stage.join(WORKER))?;
    for runtime in RUNTIME {
        package::copy_synced(&installation.root.join(runtime), &installer.join(runtime))?;
    }
    for marker in [CHANGING, WORKER_READY, APP_READY, OUTCOME] {
        remove(&stage.join(marker))?;
    }

    let mut changes = Vec::new();
    for path in paths {
        let destination = target(&installation.root, &path)?;
        let original = check_kind(&destination, false)?;
        if original {
            let from = kit.join("new").join(&path);
            if path != EXE
                && package::hash(File::open(&destination)?)? == package::hash(File::open(from)?)?
            {
                continue;
            }
            let backup = kit.join("old").join(&path);
            fs::create_dir_all(backup.parent().unwrap())?;
            package::copy_synced(&destination, &backup)?;
        }
        changes.push(Change { path, original });
    }

    let plan = Plan {
        version,
        parent_pid: process::id(),
        args: env::args_os().skip(1).map(|arg| wide(&arg)).collect(),
        cwd: wide(env::current_dir()?.as_os_str()),
        changes,
    };
    package::write_synced(
        &kit.join("plan"),
        &serde_json::to_vec(&plan).map_err(io::Error::other)?,
    )?;
    replace(&kit.join("plan"), &stage.join(PLAN))?;
    let stage = stage.clone();
    drop(preparation);
    let startup = worker_command(&stage, "--apply-update").and_then(|mut worker| {
        if wait_for(
            &mut worker,
            &stage.join(WORKER_READY),
            Duration::from_secs(8),
        )? {
            Ok(())
        } else {
            let _ = worker.kill();
            let _ = worker.wait();
            Err(io::Error::other("Photo Roll installer did not start"))
        }
    });
    if startup.is_err() {
        remove(&stage.join(PLAN))?;
    }
    startup
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn wait_for(child: &mut Child, signal: &Path, duration: Duration) -> io::Result<bool> {
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            return Ok(false);
        }
        if exists(signal) {
            return Ok(true);
        }
        if start.elapsed() >= duration {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_instance(instance: &File, duration: Duration) -> io::Result<()> {
    let start = Instant::now();
    while instance.try_lock().is_err() {
        if start.elapsed() >= duration {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Photo Roll is still running",
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn apply(root: &Path, stage: &Path, plan: &Plan) -> io::Result<()> {
    package::write_synced(&stage.join(CHANGING), b"1")?;
    for change in &plan.changes {
        let path = target(root, &change.path)?;
        check_kind(&path, false)?;
        replace(&stage.join("kit/new").join(&change.path), &path)?;
        #[cfg(feature = "update-test-source")]
        if env::var_os("PHOTO_ROLL_UPDATE_TEST_INTERRUPT").as_deref()
            == Some(OsStr::new(&change.path))
        {
            process::exit(86);
        }
    }
    Ok(())
}

fn rollback(root: &Path, stage: &Path, plan: &Plan) -> io::Result<()> {
    if !exists(&stage.join(CHANGING)) {
        return Ok(());
    }
    for change in plan.changes.iter().rev() {
        if exists(&stage.join("kit/new").join(&change.path)) {
            continue;
        }
        let path = target(root, &change.path)?;
        check_kind(&path, false)?;
        if change.original {
            let backup = stage.join("kit/old").join(&change.path);
            if exists(&backup) {
                replace(&backup, &path)?;
            }
        } else {
            remove(&path)?;
        }
    }
    Ok(())
}

fn launch(root: &Path, plan: &Plan, updating: bool) -> io::Result<Child> {
    let mut command = Command::new(root.join(EXE));
    command
        .args(plan.args.iter().map(|arg| OsString::from_wide(arg)))
        .current_dir(OsString::from_wide(&plan.cwd))
        .env_remove(BOOT);
    if updating {
        command.env(BOOT, "1");
    }
    command.spawn()
}

fn wait_for_restart(root: &Path, stage: &Path, plan: &Plan) -> io::Result<()> {
    let mut child = launch(root, plan, true)?;
    let ready = wait_for(&mut child, &stage.join(APP_READY), Duration::from_secs(55));
    if matches!(ready, Ok(true)) {
        return Ok(());
    }
    let _ = child.kill();
    child.wait()?;
    Err(io::Error::other("Updated Photo Roll did not become ready"))
}

fn report(stage: &Path, outcome: &str) {
    let _ = package::write_synced(&stage.join(OUTCOME), outcome.as_bytes());
}

fn run_worker(root: &Path, recover: bool) -> io::Result<()> {
    let stage = root.join(STAGE);
    let (instance, transaction) = lock_paths(root)?;
    if transaction.try_lock().is_err() {
        return Ok(());
    }
    let plan = read_plan(&stage)?;
    if !recover {
        // The helper acquires the kernel handle before telling the parent it can close.
        let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, plan.parent_pid) }
            .map_err(io::Error::other)?;
        let ready = package::write_synced(&stage.join(WORKER_READY), b"1");
        let exited =
            ready.is_ok() && unsafe { WaitForSingleObject(parent, 120_000) } == WAIT_OBJECT_0;
        let _ = unsafe { CloseHandle(parent) };
        ready?;
        if !exited {
            report(&stage, "shutdown_failed");
            remove(&stage.join(PLAN))?;
            return Ok(());
        }
    }
    if wait_for_instance(&instance, Duration::from_secs(120)).is_err() {
        report(&stage, "shutdown_failed");
        remove(&stage.join(PLAN))?;
        return Ok(());
    }
    if !recover && !exists(&stage.join(CHANGING)) {
        let applied = apply(root, &stage, &plan);
        instance.unlock()?;
        if applied.is_ok() && wait_for_restart(root, &stage, &plan).is_ok() {
            report(&stage, "installed");
            remove(&stage.join(PLAN))?;
            let _ = fs::remove_dir_all(stage.join("kit"));
            return Ok(());
        }
        wait_for_instance(&instance, Duration::from_secs(15))?;
    }
    rollback(root, &stage, &plan)?;
    report(&stage, "rolled_back");
    remove(&stage.join(PLAN))?;
    let _ = fs::remove_dir_all(stage.join("kit"));
    drop(instance);
    drop(transaction);
    launch(root, &plan, false)?;
    Ok(())
}

pub fn helper(mode: &str) -> ! {
    let Ok(exe) = env::current_exe().and_then(|path| path.canonicalize()) else {
        process::exit(2);
    };
    let Some(root) = exe
        .ancestors()
        .nth(3)
        .filter(|root| exe == root.join(STAGE).join(WORKER))
    else {
        process::exit(2);
    };
    let result = run_worker(root, mode == "--recover-update");
    if let Err(error) = &result {
        if let Ok(exe) = env::current_exe() {
            if let Some(stage) = exe.ancestors().nth(2) {
                report(stage, "recovery_required");
                let _ =
                    package::write_synced(&stage.join("error.log"), error.to_string().as_bytes());
                if !read_plan(stage)
                    .is_ok_and(|plan| plan.args.contains(&wide(OsStr::new("--background-check"))))
                {
                    notify("РќРµ СѓРґР°Р»РѕСЃСЊ Р·Р°РІРµСЂС€РёС‚СЊ РІРѕСЃСЃС‚Р°РЅРѕРІР»РµРЅРёРµ Photo Roll. Р—Р°РєСЂРѕР№С‚Рµ РґСЂСѓРіРёРµ РїСЂРѕРіСЂР°РјРјС‹, РёСЃРїРѕР»СЊР·СѓСЋС‰РёРµ С„Р°Р№Р»С‹ Photo Roll, Рё СЃРЅРѕРІР° Р·Р°РїСѓСЃС‚РёС‚Рµ Photo Roll.exe.");
                }
            }
        }
    }
    process::exit(i32::from(result.is_err()))
}

pub fn notify(message: &str) {
    let message: Vec<_> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            windows::core::w!("Photo Roll"),
            MB_OK | MB_ICONERROR,
        )
    };
}

#[tauri::command]
pub fn update_window_ready(
    app: AppHandle,
    installation: State<'_, Installation>,
) -> Result<(), ()> {
    if installation.pending_boot {
        #[cfg(feature = "update-test-source")]
        if env::var_os("PHOTO_ROLL_UPDATE_TEST_RESTART_FAIL").is_some() {
            process::exit(85);
        }
        let stage = installation.root.join(STAGE);
        let plan = read_plan(&stage).map_err(|_| ())?;
        if plan.version != app.package_info().version.to_string() {
            return Err(());
        }
        package::write_synced(&stage.join(APP_READY), b"1").map_err(|_| ())?;
    }
    Ok(())
}

#[tauri::command]
pub fn update_outcome(installation: State<'_, Installation>) -> Option<String> {
    let path = installation.root.join(STAGE).join(OUTCOME);
    fs::read_to_string(path).ok()
}
