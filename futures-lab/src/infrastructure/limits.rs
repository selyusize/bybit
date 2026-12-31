use crate::{
    Error,
    simulation::{
        entity::limits::{LimitBook, LimitEntry, LimitPin, LimitSpec},
        port::limits::Journal,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINE: usize = 32 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u8,
    spec: LimitSpec,
}

pub(crate) struct LocalLimitsJournal {
    file: File,
    path: PathBuf,
    bytes: u64,
    failed: bool,
}

impl LocalLimitsJournal {
    pub(crate) fn create(path: &Path, book: &LimitBook) -> Result<Self, Error> {
        let path = absolute(path)?;
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| Error::LimitsStorage)?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::LimitsBusy,
            TryLockError::Error(_) => Error::LimitsStorage,
        })?;
        let mut journal = Self {
            file,
            path,
            bytes: 0,
            failed: false,
        };
        let header = Header {
            version: 1,
            spec: book.spec().clone(),
        };
        journal.write_line(&header)?;
        File::open(journal.path.parent().ok_or(Error::LimitsStorage)?)
            .and_then(|parent| parent.sync_all())
            .map_err(|_| Error::LimitsStorage)?;
        Ok(journal)
    }

    pub(crate) fn open(path: &Path, expected: &LimitPin) -> Result<(Self, LimitBook), Error> {
        let path = absolute(path)?;
        let before = fs::symlink_metadata(&path).map_err(|_| Error::LimitsStorage)?;
        if !before.is_file() {
            return Err(Error::LimitsStorage);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|_| Error::LimitsStorage)?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::LimitsBusy,
            TryLockError::Error(_) => Error::LimitsStorage,
        })?;
        let meta = file.metadata().map_err(|_| Error::LimitsStorage)?;
        if !same_inode(&before, &meta) {
            return Err(Error::LimitsStorage);
        }
        if meta.len() == 0 || meta.len() > MAX_BYTES {
            return Err(Error::LimitsIntegrity);
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::LimitsStorage)?;
        if bytes.len() as u64 != meta.len() || bytes.last() != Some(&b'\n') {
            return Err(Error::LimitsIntegrity);
        }
        let mut lines = bytes[..bytes.len() - 1].split(|&b| b == b'\n');
        let header_bytes = lines.next().ok_or(Error::LimitsIntegrity)?;
        let header: Header = decode(header_bytes)?;
        if header.version != 1 {
            return Err(Error::LimitsIntegrity);
        }
        let mut book = LimitBook::new(header.spec).map_err(|_| Error::LimitsIntegrity)?;
        if serde_json::to_vec(&Header {
            version: 1,
            spec: book.spec().clone(),
        })
        .map_err(|_| Error::LimitsIntegrity)?
            != header_bytes
        {
            return Err(Error::LimitsIntegrity);
        }
        for line in lines {
            book.restore(decode::<LimitEntry>(line)?)?;
        }
        book.verify_prefix(expected)?;
        let journal = Self {
            file,
            path,
            bytes: meta.len(),
            failed: false,
        };
        journal.check()?;
        Ok((journal, book))
    }

    fn check(&self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::LimitsStorage);
        }
        let actual = fs::symlink_metadata(&self.path).map_err(|_| Error::LimitsStorage)?;
        let opened = self.file.metadata().map_err(|_| Error::LimitsStorage)?;
        if !actual.is_file() || !same_inode(&actual, &opened) || opened.len() != self.bytes {
            return Err(Error::LimitsStorage);
        }
        Ok(())
    }

    fn write_line<T: Serialize>(&mut self, value: &T) -> Result<(), Error> {
        self.check()?;
        let mut bytes = serde_json::to_vec(value).map_err(|_| Error::LimitsIntegrity)?;
        if bytes.len() > MAX_LINE {
            return Err(Error::LimitsCapacity);
        }
        bytes.push(b'\n');
        let end = self
            .bytes
            .checked_add(bytes.len() as u64)
            .ok_or(Error::LimitsCapacity)?;
        if end > MAX_BYTES {
            return Err(Error::LimitsCapacity);
        }
        self.failed = true;
        self.file
            .write_all(&bytes)
            .and_then(|()| self.file.sync_all())
            .map_err(|_| Error::LimitsStorage)?;
        self.bytes = end;
        self.failed = false;
        if let Err(error) = self.check() {
            self.failed = true;
            return Err(error);
        }
        Ok(())
    }
}

impl Journal for LocalLimitsJournal {
    fn ensure_ready(&self) -> Result<(), Error> {
        self.check()
    }

    fn append(&mut self, entry: &LimitEntry) -> Result<(), Error> {
        self.write_line(entry)
    }
}

fn absolute(path: &Path) -> Result<PathBuf, Error> {
    let name = path.file_name().ok_or(Error::LimitsStorage)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|_| Error::LimitsStorage)?;
    Ok(parent.join(name))
}

fn same_inode(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn decode<T: for<'a> Deserialize<'a> + Serialize>(line: &[u8]) -> Result<T, Error> {
    if line.is_empty() || line.len() > MAX_LINE {
        return Err(Error::LimitsIntegrity);
    }
    let value = serde_json::from_slice(line).map_err(|_| Error::LimitsIntegrity)?;
    if serde_json::to_vec(&value).map_err(|_| Error::LimitsIntegrity)? != line {
        return Err(Error::LimitsIntegrity);
    }
    Ok(value)
}
