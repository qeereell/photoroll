use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::State;

use super::LibraryState;

const CHUNK: usize = 256 * 1024;
const PAGE: usize = 20;
const MEMBERS: usize = 12;
const AVAILABLE: &str = "EXISTS (SELECT 1 FROM root_files r JOIN roots s ON s.id=r.root_id
    WHERE r.photo_id=p.id AND r.available=1)";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum Status {
    #[default]
    Idle,
    Running,
    Cancelling,
    Cancelled,
    Failed,
    Complete,
}

#[derive(Clone, Copy, Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Inventory,
    Hash,
    Verify,
}

#[derive(Clone, Serialize, Default)]
pub struct Progress {
    id: u64,
    status: Status,
    phase: Phase,
    processed: usize,
    total: usize,
    inspected: usize,
    skipped: usize,
    issues: Vec<String>,
    failure: Option<String>,
    groups: usize,
    files: usize,
}

#[derive(Clone, Serialize)]
pub struct Member {
    id: i64,
    revision: i64,
    path: String,
    modified_ms: Option<u64>,
}

struct Group {
    size: u64,
    digest: [u8; 32],
    members: Vec<Candidate>,
}

#[derive(Serialize)]
pub struct GroupPage {
    index: usize,
    size: u64,
    count: usize,
    members: Vec<Member>,
}

#[derive(Default)]
struct Job {
    progress: Progress,
    cancel: Arc<AtomicBool>,
    groups: Vec<Group>,
}

#[derive(Clone, Default)]
pub struct Duplicates(Arc<Mutex<Job>>, Arc<tokio::sync::Mutex<()>>);

impl Duplicates {
    pub fn ensure_idle(&self) -> Result<(), String> {
        let job = self.0.lock().unwrap();
        if matches!(job.progress.status, Status::Running | Status::Cancelling) {
            return Err("Дождитесь окончания поиска дубликатов и повторите сброс.".into());
        }
        Ok(())
    }

    pub fn lock_catalog_edit(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        self.1
            .clone()
            .try_lock_owned()
            .map_err(|_| "Дождитесь окончания операции с каталогом.".into())
    }

    pub fn invalidate(&self) {
        let mut job = self.0.lock().unwrap();
        job.cancel.store(true, Ordering::Relaxed);
        let id = job.progress.id + 1;
        *job = Job::default();
        job.progress.id = id;
    }
}

#[tauri::command]
pub fn duplicate_status(state: State<'_, Duplicates>) -> Progress {
    state.0.lock().unwrap().progress.clone()
}

#[tauri::command]
pub fn duplicate_start(
    duplicates: State<'_, Duplicates>,
    state: LibraryState<'_>,
) -> Result<Progress, String> {
    let _edit = duplicates.lock_catalog_edit()?;
    let mut job = duplicates.0.lock().unwrap();
    if matches!(job.progress.status, Status::Running | Status::Cancelling) {
        return Ok(job.progress.clone());
    }
    let progress = Progress {
        id: job.progress.id + 1,
        status: Status::Running,
        ..Progress::default()
    };
    *job = Job {
        progress: progress.clone(),
        ..Job::default()
    };
    let cancel = job.cancel.clone();
    let shared = duplicates.0.clone();
    let database = state.database.clone();
    let start = progress.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut reporter = Reporter {
            progress: start,
            last_report: Instant::now(),
            cancel,
            shared: &shared,
        };
        let outcome = scan(&database, &mut reporter);
        let mut job = shared.lock().unwrap();
        if job.progress.id != reporter.progress.id {
            return;
        }
        reporter.progress.status = match outcome {
            _ if job.cancel.load(Ordering::Relaxed) => Status::Cancelled,
            Err(error) => {
                reporter.progress.failure = Some(error.to_string());
                Status::Failed
            }
            Ok(groups) => {
                reporter.progress.groups = groups.len();
                reporter.progress.files = groups.iter().map(|g| g.members.len()).sum();
                job.groups = groups;
                Status::Complete
            }
        };
        job.progress = reporter.progress;
    });
    Ok(progress)
}

#[tauri::command]
pub fn duplicate_cancel(state: State<'_, Duplicates>, id: u64) -> Progress {
    let mut job = state.0.lock().unwrap();
    if job.progress.id == id && job.progress.status == Status::Running {
        job.cancel.store(true, Ordering::Relaxed);
        job.progress.status = Status::Cancelling;
    }
    job.progress.clone()
}

#[tauri::command]
pub fn duplicate_groups(
    state: State<'_, Duplicates>,
    id: u64,
    offset: usize,
) -> Result<Vec<GroupPage>, String> {
    let job = state.0.lock().unwrap();
    if job.progress.id != id || job.progress.status != Status::Complete {
        return Err("Результаты поиска обновились.".into());
    }
    Ok(job
        .groups
        .iter()
        .enumerate()
        .filter(|(_, group)| group.members.len() > 1)
        .skip(offset)
        .take(PAGE)
        .map(|(index, group)| GroupPage {
            index,
            size: group.size,
            count: group.members.len(),
            members: group
                .members
                .iter()
                .take(MEMBERS)
                .map(Candidate::display)
                .collect(),
        })
        .collect())
}

#[tauri::command]
pub fn duplicate_members(
    state: State<'_, Duplicates>,
    id: u64,
    index: usize,
    offset: usize,
) -> Result<Vec<Member>, String> {
    let job = state.0.lock().unwrap();
    if job.progress.id != id || job.progress.status != Status::Complete {
        return Err("Результаты поиска обновились.".into());
    }
    let group = job
        .groups
        .get(index)
        .filter(|group| group.members.len() > 1)
        .ok_or("Группа копий недоступна.")?;
    Ok(group
        .members
        .iter()
        .skip(offset)
        .take(MEMBERS)
        .map(Candidate::display)
        .collect())
}

#[tauri::command]
pub async fn duplicate_reveal(state: LibraryState<'_>, id: i64) -> Result<(), String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let photo = photobase_core::catalog::get_photo(&database, id).map_err(super::error)?;
        let path = Path::new(&photo.path);
        let (_file, _) = open(path).map_err(|e| format!("Фотография недоступна: {e}"))?;
        super::video_shell::reveal(path)
            .map_err(|_| "Не удалось показать фотографию в Проводнике.".into())
    })
    .await
    .map_err(super::error)?
}

#[tauri::command]
pub async fn duplicate_recycle(
    duplicates: State<'_, Duplicates>,
    state: LibraryState<'_>,
    id: u64,
    index: usize,
    keep_id: i64,
    recycle_id: i64,
) -> Result<Progress, String> {
    let edit = duplicates.lock_catalog_edit()?;
    let shared = duplicates.0.clone();
    let scan = state.scan.clone();
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _edit = edit;
        let _scan_idle = scan.lock_idle().map_err(super::error)?;
        let (keep, target, digest) = {
            let job = shared.lock().unwrap();
            if job.progress.id != id || job.progress.status != Status::Complete {
                return Err("Результаты поиска обновились.".into());
            }
            let group = job.groups.get(index).ok_or("Группа копий недоступна.")?;
            if keep_id == recycle_id || group.members.len() < 2 {
                return Err("Выберите две разные копии из группы.".into());
            }
            let member = |id| {
                group
                    .members
                    .iter()
                    .find(|c| c.member.id == id)
                    .cloned()
                    .ok_or("Выбранная копия больше не входит в группу.")
            };
            (member(keep_id)?, member(recycle_id)?, group.digest)
        };
        let (catalog_result, moved) = recycle_pair(&database, &keep, &target, digest);
        let mut job = shared.lock().unwrap();
        if moved {
            job.groups[index]
                .members
                .retain(|c| c.member.id != recycle_id);
            job.progress.groups = job.groups.iter().filter(|g| g.members.len() > 1).count();
            job.progress.files = job
                .groups
                .iter()
                .filter(|g| g.members.len() > 1)
                .map(|g| g.members.len())
                .sum();
        }
        catalog_result?;
        Ok(job.progress.clone())
    })
    .await
    .map_err(super::error)?
}

fn recycle_pair(
    database: &Path,
    keep: &Candidate,
    target: &Candidate,
    digest: [u8; 32],
) -> (Result<(), String>, bool) {
    let mut moved = false;
    let result = (|| {
        let changed =
            |err| format!("Пара изменилась или недоступна. Запустите поиск ещё раз. {err}");
        let database_error = |err| format!("Не удалось обновить каталог. {err}");
        let mut db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(database_error)?;
        db.busy_timeout(Duration::from_secs(3))
            .map_err(database_error)?;
        db.pragma_update(None, "foreign_keys", "ON")
            .map_err(database_error)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        for candidate in [keep, target] {
            let available = tx
                .query_row(
                    &format!(
                        "SELECT EXISTS (SELECT 1 FROM photos p
                    WHERE p.id=?1 AND p.content_revision=?2 AND p.path=?3 AND {AVAILABLE})"
                    ),
                    rusqlite::params![
                        candidate.member.id,
                        candidate.member.revision,
                        candidate.member.path
                    ],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(database_error)?;
            if !available {
                return Err("Каталог изменился. Запустите поиск ещё раз.".into());
            }
        }
        if keep.stamp.identity == target.stamp.identity {
            return Err("Выберите два отдельных файла.".into());
        }
        let mut survivor = keep.open().map_err(changed)?;
        let mut source = target.open_for_recycle().map_err(changed)?;
        let mut left = vec![0; CHUNK];
        let mut right = vec![0; CHUNK];
        let mut sha = Sha256::new();
        let mut remaining = target.stamp.len;
        while remaining != 0 {
            let n = remaining.min(CHUNK as u64) as usize;
            survivor.read_exact(&mut left[..n]).map_err(changed)?;
            source.read_exact(&mut right[..n]).map_err(changed)?;
            if left[..n] != right[..n] {
                return Err("Содержимое файлов различается. Запустите поиск ещё раз.".into());
            }
            sha.update(&left[..n]);
            remaining -= n as u64;
        }
        if digest != <[u8; 32]>::from(sha.finalize()) {
            return Err("Содержимое файлов изменилось. Запустите поиск ещё раз.".into());
        }
        keep.finish(&survivor).map_err(changed)?;
        target.finish(&source).map_err(changed)?;
        // Stage the update while holding the SQLite writer lock. Any error before
        // the Shell confirmation rolls it back, including trigger/constraint errors.
        let count = tx
            .execute(
                "UPDATE root_files SET available=0 WHERE photo_id=?1 AND available=1",
                [target.member.id],
            )
            .map_err(database_error)?;
        if count == 0 {
            return Err("Копия уже недоступна. Запустите поиск ещё раз.".into());
        }
        #[cfg(windows)]
        super::duplicate_recycle::recycle(target, keep, source, survivor)?;
        #[cfg(not(windows))]
        return Err("Системная корзина Windows недоступна.".into());
        moved = true;
        // If a file appeared at the same path during the handoff, reindex it normally.
        if !fs::symlink_metadata(&target.member.path)
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            return Err("Windows подтвердила перемещение, но исходный путь требует проверки. Пересканируйте папку.".into());
        }
        tx.commit().map_err(|e| {
            format!("Файл в корзине Windows, но каталог не обновился. Пересканируйте папку. {e}")
        })
    })();
    (result, moved)
}

struct Reporter<'a> {
    progress: Progress,
    last_report: Instant,
    cancel: Arc<AtomicBool>,
    shared: &'a Mutex<Job>,
}

impl Reporter<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("Поиск отменён"));
        }
        Ok(())
    }

    fn publish(&mut self) {
        let mut job = self.shared.lock().unwrap();
        if job.progress.id == self.progress.id && job.progress.status == Status::Running {
            job.progress = self.progress.clone();
        }
        self.last_report = Instant::now();
    }

    fn phase(&mut self, phase: Phase, total: usize) {
        self.progress.phase = phase;
        self.progress.total = total;
        self.progress.processed = 0;
        self.publish();
    }

    fn advance(&mut self) {
        self.progress.processed += 1;
        if self.last_report.elapsed() >= Duration::from_millis(120) {
            self.publish();
        }
    }

    fn skip(&mut self, member: &Member, error: io::Error) -> io::Result<()> {
        self.check()?;
        self.progress.skipped += 1;
        if self.progress.issues.len() < 12 {
            self.progress.issues.push(format!(
                "{} — {}",
                super::video_shell::shell_path(Path::new(&member.path)),
                error
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FileId(u64, [u8; 16]);

#[derive(Clone, PartialEq, Eq, Hash)]
struct Stamp {
    identity: FileId,
    len: u64,
    modified: SystemTime,
    changed: i64,
}

fn stamp(file: &File, meta: &Metadata) -> io::Result<Stamp> {
    #[cfg(windows)]
    let (identity, changed) = {
        use std::{ffi::c_void, os::windows::io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
                FILE_ID_INFO,
            },
        };

        let handle = HANDLE(file.as_raw_handle());
        let mut id = FILE_ID_INFO::default();
        let mut basic = FILE_BASIC_INFO::default();
        // These POD structures match the requested information classes.
        unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut id as *mut FILE_ID_INFO).cast::<c_void>(),
                size_of::<FILE_ID_INFO>() as u32,
            )?;
            GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast::<c_void>(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )?;
        }
        if id.FileId.Identifier == [0; 16] {
            return Err(io::Error::other("Накопитель не вернул идентификатор файла"));
        }
        (
            FileId(id.VolumeSerialNumber, id.FileId.Identifier),
            basic.ChangeTime,
        )
    };

    #[cfg(unix)]
    let (identity, changed) = {
        use std::os::unix::fs::MetadataExt;
        let _ = file;
        let mut id = [0; 16];
        id[..8].copy_from_slice(&meta.ino().to_le_bytes());
        (
            FileId(meta.dev(), id),
            meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
        )
    };
    Ok(Stamp {
        identity,
        len: meta.len(),
        modified: meta.modified()?,
        changed,
    })
}

fn open(path: &Path) -> io::Result<(File, Stamp)> {
    open_with_sharing(path, false)
}

fn open_with_sharing(path: &Path, allow_rename: bool) -> io::Result<(File, Stamp)> {
    // The catalog stores paths under roots in canonical form and skips reparse points.
    // Recheck the live path so a replaced junction or symlink cannot expand the search.
    if fs::canonicalize(path)? != path {
        return Err(io::Error::other("Путь к фотографии изменился"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        // Shell needs to rename the copy. Writes remain blocked until it finishes.
        options.share_mode(FILE_SHARE_READ.0 | if allow_rename { FILE_SHARE_DELETE.0 } else { 0 });
    }
    let file = options.open(path)?;
    if fs::canonicalize(path)? != path {
        return Err(io::Error::other("Путь к фотографии изменился"));
    }
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("Путь больше не указывает на файл"));
    }
    let stamp = stamp(&file, &meta)?;
    Ok((file, stamp))
}

#[derive(Clone)]
pub(super) struct Candidate {
    member: Member,
    stamp: Stamp,
}

impl Candidate {
    fn display(&self) -> Member {
        let mut member = self.member.clone();
        member.path = super::video_shell::shell_path(self.path());
        member.modified_ms = self
            .stamp
            .modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|d| d.as_millis().try_into().ok());
        member
    }

    pub(super) fn path(&self) -> &Path {
        Path::new(&self.member.path)
    }

    fn open(&self) -> io::Result<File> {
        let (file, actual) = open(Path::new(&self.member.path))?;
        if actual != self.stamp {
            return Err(io::Error::other("Файл изменился во время поиска"));
        }
        Ok(file)
    }

    fn open_for_recycle(&self) -> io::Result<File> {
        let (file, actual) = open_with_sharing(self.path(), true)?;
        if actual != self.stamp {
            return Err(io::Error::other("Файл изменился после поиска"));
        }
        Ok(file)
    }

    pub(super) fn finish(&self, file: &File) -> io::Result<()> {
        if stamp(file, &file.metadata()?)? != self.stamp {
            return Err(io::Error::other("Файл изменился во время чтения"));
        }
        Ok(())
    }

    pub(super) fn recheck_path(&self) -> io::Result<()> {
        self.open_for_recycle().map(drop)
    }
}

fn hash(candidate: &Candidate, report: &Reporter<'_>, buffer: &mut [u8]) -> io::Result<[u8; 32]> {
    let mut file = candidate.open()?;
    let mut sha = Sha256::new();
    let mut left = candidate.stamp.len;
    while left != 0 {
        report.check()?;
        let n = left.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n])?;
        sha.update(&buffer[..n]);
        left -= n as u64;
    }
    candidate.finish(&file)?;
    Ok(sha.finalize().into())
}

enum CompareError {
    Reference(io::Error),
    Candidate(io::Error),
    Cancelled(io::Error),
}

fn equal(
    a: &Candidate,
    b: &Candidate,
    report: &Reporter<'_>,
    left_buf: &mut [u8],
    right_buf: &mut [u8],
) -> Result<bool, CompareError> {
    use CompareError::{Cancelled, Candidate, Reference};

    let mut left = a.open().map_err(Reference)?;
    let mut right = b.open().map_err(Candidate)?;
    let mut remaining = a.stamp.len;
    let mut equal = true;
    if a.stamp.identity != b.stamp.identity {
        while remaining != 0 {
            report.check().map_err(Cancelled)?;
            let n = remaining.min(left_buf.len() as u64) as usize;
            left.read_exact(&mut left_buf[..n]).map_err(Reference)?;
            right.read_exact(&mut right_buf[..n]).map_err(Candidate)?;
            if left_buf[..n] != right_buf[..n] {
                equal = false;
                break;
            }
            remaining -= n as u64;
        }
    }
    a.finish(&left).map_err(Reference)?;
    b.finish(&right).map_err(Candidate)?;
    Ok(equal)
}

fn inventory(
    database: &Path,
    report: &mut Reporter<'_>,
) -> Result<BTreeMap<u64, Vec<Candidate>>, Box<dyn std::error::Error>> {
    let mut by_size: BTreeMap<u64, Vec<Candidate>> = BTreeMap::new();
    let mut db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(3))?;
    let tx = db.transaction()?;
    let count = tx.query_row(
        &format!("SELECT count(*) FROM photos p WHERE {AVAILABLE}"),
        [],
        |r| r.get::<_, i64>(0),
    )?;
    report.phase(Phase::Inventory, usize::try_from(count)?);
    // Keep an SQLite snapshot only while reading the inventory, never during hashing.
    // Collect rows first so slow or unavailable drives cannot hold that snapshot open.
    let members = {
        let mut query = tx.prepare(&format!(
            "SELECT p.id,p.content_revision,p.path FROM photos p WHERE {AVAILABLE} ORDER BY p.id"
        ))?;
        let mut rows = query.query([])?;
        let mut members = Vec::new();
        while let Some(row) = rows.next()? {
            report.check()?;
            members.push(Member {
                id: row.get(0)?,
                revision: row.get(1)?,
                path: row.get(2)?,
                modified_ms: None,
            });
        }
        members
    };
    tx.commit()?;
    for member in members {
        report.check()?;
        match open(Path::new(&member.path)) {
            Ok((_, stamp)) => by_size
                .entry(stamp.len)
                .or_default()
                .push(Candidate { member, stamp }),
            Err(error) => report.skip(&member, error)?,
        }
        report.progress.inspected += 1;
        report.advance();
    }
    by_size.retain(|_, candidates| candidates.len() > 1);
    Ok(by_size)
}

fn scan(
    database: &Path,
    report: &mut Reporter<'_>,
) -> Result<Vec<Group>, Box<dyn std::error::Error>> {
    let by_size = inventory(database, report)?;
    let mut by_digest: BTreeMap<(u64, [u8; 32]), Vec<Candidate>> = BTreeMap::new();
    report.phase(Phase::Hash, by_size.values().map(Vec::len).sum());
    let mut left_buf = vec![0; CHUNK];
    let mut right_buf = vec![0; CHUNK];
    for (size, candidates) in by_size {
        // A hard link shares the same bytes and change stamp. Check each alias is
        // live before reusing the digest so another alias can survive a missing path.
        let mut digests = HashMap::new();
        for candidate in candidates {
            report.check()?;
            let digest = match digests.get(&candidate.stamp) {
                Some(&digest) => candidate.open().map(|_| digest),
                None => hash(&candidate, report, &mut left_buf),
            };
            match digest {
                Ok(digest) => {
                    digests.insert(candidate.stamp.clone(), digest);
                    by_digest.entry((size, digest)).or_default().push(candidate);
                }
                Err(error) => report.skip(&candidate.member, error)?,
            }
            report.advance();
        }
    }
    by_digest.retain(|_, candidates| candidates.len() > 1);
    report.phase(Phase::Verify, by_digest.values().map(Vec::len).sum());
    let mut groups = Vec::new();
    for ((size, digest), candidates) in by_digest {
        let mut verified: Vec<Vec<Candidate>> = Vec::new();
        'candidate: for candidate in candidates {
            report.check()?;
            report.advance();
            for class in &mut verified {
                while let Some(representative) = class.last() {
                    match equal(
                        representative,
                        &candidate,
                        report,
                        &mut left_buf,
                        &mut right_buf,
                    ) {
                        Ok(true) => {
                            class.push(candidate);
                            continue 'candidate;
                        }
                        Ok(false) => break,
                        Err(CompareError::Reference(error)) => {
                            report.skip(&class.pop().unwrap().member, error)?;
                        }
                        Err(CompareError::Candidate(error)) => {
                            report.skip(&candidate.member, error)?;
                            continue 'candidate;
                        }
                        Err(CompareError::Cancelled(error)) => return Err(error.into()),
                    }
                }
            }
            verified.push(vec![candidate]);
        }
        for class in verified {
            let mut seen = HashSet::new();
            let mut members = Vec::new();
            for candidate in class {
                report.check()?;
                if seen.contains(&candidate.stamp.identity) {
                    continue;
                }
                match candidate.open() {
                    Ok(_) => {
                        seen.insert(candidate.stamp.identity);
                        members.push(candidate);
                    }
                    Err(error) => report.skip(&candidate.member, error)?,
                }
            }
            if members.len() > 1 {
                groups.push(Group {
                    size,
                    digest,
                    members,
                });
            }
        }
    }
    groups.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.members[0].member.id.cmp(&b.members[0].member.id))
    });
    Ok(groups)
}
