use std::fs::Metadata;
use std::time::{SystemTime, UNIX_EPOCH};

/// Volume, file identifier and filesystem ChangeTime, in a fixed on-disk encoding.
pub type SourceStamp = [u8; 32];

#[derive(Debug, PartialEq, Eq)]
pub struct SourceMetadata {
    pub size: u64,
    pub modified: SystemTime,
    pub stamp: Option<SourceStamp>,
}

impl SourceMetadata {
    pub fn from_metadata(metadata: &Metadata) -> std::io::Result<Self> {
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(windows)]
            stamp: None,
            #[cfg(unix)]
            stamp: {
                use std::os::unix::fs::MetadataExt;
                let mut id = [0; 16];
                id[..8].copy_from_slice(&metadata.ino().to_le_bytes());
                id[8..].copy_from_slice(&metadata.ctime_nsec().to_le_bytes());
                make_stamp(metadata.dev(), id, metadata.ctime())
            },
            #[cfg(not(any(windows, unix)))]
            stamp: None,
        })
    }

    pub fn modified_key(&self) -> String {
        modified_key(self.modified)
    }

    pub fn read(path: &std::path::Path) -> std::io::Result<Self> {
        #[cfg(windows)]
        if let Ok(metadata) = windows_metadata(path) {
            return Ok(metadata);
        }
        Self::from_metadata(&std::fs::metadata(path)?)
    }

    pub fn same_version(&self, other: &Self) -> bool {
        self.size == other.size
            && self.modified == other.modified
            && !stamp_changed(self.stamp, other.stamp)
    }
}

pub(crate) fn modified_key(modified: SystemTime) -> String {
    match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos().to_string(),
        Err(error) => format!("-{}", error.duration().as_nanos()),
    }
}

pub fn stamp_changed(old: Option<SourceStamp>, new: Option<SourceStamp>) -> bool {
    matches!((old, new), (Some(old), Some(new)) if old != new)
}

pub(crate) fn changed_after_scan(stamp: SourceStamp, started_ms: i64) -> bool {
    let changed = i64::from_le_bytes(stamp[24..].try_into().unwrap());
    #[cfg(windows)]
    let changed_ms = (i128::from(changed) - i128::from(win::FILETIME_EPOCH)) / 10_000;
    #[cfg(not(windows))]
    let changed_ms = i128::from(changed) * 1_000
        + i128::from(i64::from_le_bytes(stamp[16..24].try_into().unwrap())) / 1_000_000;
    changed_ms > i128::from(started_ms)
}

pub(crate) fn make_stamp(volume: u64, id: [u8; 16], changed: i64) -> Option<SourceStamp> {
    if id == [0; 16] || changed == 0 {
        return None;
    }
    let mut stamp = [0; 32];
    stamp[..8].copy_from_slice(&volume.to_le_bytes());
    stamp[8..24].copy_from_slice(&id);
    stamp[24..].copy_from_slice(&changed.to_le_bytes());
    Some(stamp)
}

#[cfg(windows)]
pub(crate) mod win {
    use std::{
        fs::File,
        io,
        os::windows::io::AsRawHandle,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandleEx, FILE_INFO_BY_HANDLE_CLASS},
    };

    /// The caller must pass a buffer of the appropriate layout for the class.
    pub unsafe fn info<T>(
        file: &File,
        class: FILE_INFO_BY_HANDLE_CLASS,
        output: &mut T,
    ) -> io::Result<()> {
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                class,
                std::ptr::from_mut(output).cast(),
                size_of::<T>() as u32,
            )
        }
        .map_err(|error| io::Error::from_raw_os_error((error.code().0 & 0xffff) as i32))
    }

    pub const FILETIME_EPOCH: i64 = 116_444_736_000_000_000;

    pub fn filetime(ticks: i64) -> SystemTime {
        const TICKS_PER_SEC: u64 = 10_000_000;
        let delta = ticks.abs_diff(FILETIME_EPOCH);
        let duration = Duration::new(
            delta / TICKS_PER_SEC,
            ((delta % TICKS_PER_SEC) * 100) as u32,
        );
        if ticks < FILETIME_EPOCH {
            UNIX_EPOCH - duration
        } else {
            UNIX_EPOCH + duration
        }
    }
}

#[cfg(windows)]
fn windows_metadata(path: &std::path::Path) -> std::io::Result<SourceMetadata> {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, FileStandardInfo, FILE_BASIC_INFO, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO,
    };

    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .open(path)?;
    let mut basic = FILE_BASIC_INFO::default();
    let mut standard = FILE_STANDARD_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // Each information class uses its corresponding Windows POD structure.
    let stamp = unsafe {
        win::info(&file, FileBasicInfo, &mut basic)?;
        win::info(&file, FileStandardInfo, &mut standard)?;
        win::info(&file, FileIdInfo, &mut id).ok().and_then(|_| {
            make_stamp(
                id.VolumeSerialNumber,
                id.FileId.Identifier,
                basic.ChangeTime,
            )
        })
    };
    Ok(SourceMetadata {
        size: standard.EndOfFile as u64,
        modified: win::filetime(basic.LastWriteTime),
        stamp,
    })
}
