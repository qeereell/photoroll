use crate::{is_candidate, is_reparse_point, source_stamp::SourceMetadata, videos};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) enum EntryKind {
    Directory,
    Link,
    Media(SourceMetadata),
    Other,
}

pub(crate) fn read(
    directory: &Path,
) -> io::Result<impl Iterator<Item = io::Result<(PathBuf, EntryKind)>>> {
    #[cfg(windows)]
    if let Ok(entries) = windows_entries::Entries::open(directory) {
        return Ok(Entries::Extended(entries));
    }
    Ok(Entries::Standard(fs::read_dir(directory)?))
}

enum Entries {
    Standard(fs::ReadDir),
    #[cfg(windows)]
    Extended(windows_entries::Entries),
}

impl Iterator for Entries {
    type Item = io::Result<(PathBuf, EntryKind)>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Standard(entries) => entries.next().map(|entry| {
                let entry = entry?;
                let path = entry.path();
                let file_type = entry.file_type()?;
                let kind = if file_type.is_symlink() {
                    EntryKind::Link
                } else if file_type.is_dir() {
                    if is_reparse_point(&entry.metadata()?) {
                        EntryKind::Link
                    } else {
                        EntryKind::Directory
                    }
                } else if file_type.is_file() && is_media(&path) {
                    let metadata = entry.metadata()?;
                    if is_reparse_point(&metadata) {
                        EntryKind::Link
                    } else {
                        EntryKind::Media(SourceMetadata::from_metadata(&metadata)?)
                    }
                } else {
                    EntryKind::Other
                };
                Ok((path, kind))
            }),
            #[cfg(windows)]
            Self::Extended(entries) => entries.next(),
        }
    }
}

fn is_media(path: &Path) -> bool {
    is_candidate(path) || videos::is_video(path)
}

#[cfg(windows)]
mod windows_entries {
    use super::*;
    use crate::source_stamp::{make_stamp, win};
    use std::{
        ffi::OsString,
        fs::{File, OpenOptions},
        os::windows::ffi::OsStringExt,
        os::windows::fs::OpenOptionsExt,
    };
    use windows::Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        Storage::FileSystem::{
            FileIdExtdDirectoryInfo, FileIdExtdDirectoryRestartInfo, FileIdInfo,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_EXTD_DIR_INFO, FILE_ID_INFO, FILE_LIST_DIRECTORY,
            FILE_READ_ATTRIBUTES,
        },
    };

    const WORDS: usize = 8192;
    const BUFFER_BYTES: usize = WORDS * size_of::<u64>();
    const NAME_OFFSET: usize = std::mem::offset_of!(FILE_ID_EXTD_DIR_INFO, FileName);

    pub(super) struct Entries {
        directory: PathBuf,
        handle: File,
        volume: u64,
        buffer: Box<[u64; WORDS]>,
        offset: usize,
        done: bool,
    }

    impl Entries {
        pub(super) fn open(directory: &Path) -> io::Result<Self> {
            let handle = OpenOptions::new()
                .access_mode(FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(directory)?;
            let mut id = FILE_ID_INFO::default();
            // FileIdInfo returns one FILE_ID_INFO.
            unsafe { win::info(&handle, FileIdInfo, &mut id) }?;
            let mut entries = Self {
                directory: directory.to_owned(),
                handle,
                volume: id.VolumeSerialNumber,
                buffer: Box::new([0; WORDS]),
                offset: BUFFER_BYTES,
                done: false,
            };
            entries.refill(true)?;
            Ok(entries)
        }

        fn refill(&mut self, restart: bool) -> io::Result<()> {
            let class = if restart {
                FileIdExtdDirectoryRestartInfo
            } else {
                FileIdExtdDirectoryInfo
            };
            // Both classes return variable-length records in the aligned buffer.
            match unsafe { win::info(&self.handle, class, &mut *self.buffer) } {
                Ok(()) => self.offset = 0,
                Err(error) if error.raw_os_error() == Some(ERROR_NO_MORE_FILES.0 as i32) => {
                    self.done = true
                }
                Err(error) => return Err(error),
            }
            Ok(())
        }

        fn entry(&mut self) -> io::Result<Option<(PathBuf, EntryKind)>> {
            let invalid = || {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid Windows directory entry",
                )
            };
            let remaining = BUFFER_BYTES - self.offset;
            if remaining < size_of::<FILE_ID_EXTD_DIR_INFO>() {
                return Err(invalid());
            }
            let raw = self.buffer.as_ptr().cast::<u8>();
            // The buffer is initialized and the fixed prefix is within its bounds.
            let entry = unsafe {
                raw.add(self.offset)
                    .cast::<FILE_ID_EXTD_DIR_INFO>()
                    .read_unaligned()
            };
            let name_len = entry.FileNameLength as usize;
            let next = entry.NextEntryOffset as usize;
            let used = NAME_OFFSET + name_len;
            if name_len == 0
                || name_len % 2 != 0
                || used > remaining
                || (next != 0 && (next < used || next >= remaining || next % 8 != 0))
            {
                return Err(invalid());
            }
            // Windows provides aligned UTF-16 code units within the checked record.
            let name = unsafe {
                std::slice::from_raw_parts(
                    raw.add(self.offset + NAME_OFFSET).cast::<u16>(),
                    name_len / 2,
                )
            };
            self.offset = if next == 0 {
                BUFFER_BYTES
            } else {
                self.offset + next
            };
            if name == [46] || name == [46, 46] {
                return Ok(None);
            }
            let path = self.directory.join(OsString::from_wide(name));
            let kind = if entry.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                EntryKind::Link
            } else if entry.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                EntryKind::Directory
            } else if is_media(&path) {
                let stamp = make_stamp(self.volume, entry.FileId.Identifier, entry.ChangeTime);
                EntryKind::Media(SourceMetadata {
                    size: u64::try_from(entry.EndOfFile).map_err(|_| invalid())?,
                    modified: win::filetime(entry.LastWriteTime),
                    stamp,
                })
            } else {
                EntryKind::Other
            };
            Ok(Some((path, kind)))
        }
    }

    impl Iterator for Entries {
        type Item = io::Result<(PathBuf, EntryKind)>;

        fn next(&mut self) -> Option<Self::Item> {
            while !self.done {
                if self.offset == BUFFER_BYTES {
                    if let Err(error) = self.refill(false) {
                        self.done = true;
                        return Some(Err(error));
                    }
                    if self.done {
                        break;
                    }
                }
                match self.entry() {
                    Ok(Some(entry)) => return Some(Ok(entry)),
                    Ok(None) => {}
                    Err(error) => {
                        self.done = true;
                        return Some(Err(error));
                    }
                }
            }
            None
        }
    }
}
