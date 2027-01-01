use super::{MAX_JOURNAL_BYTES, MAX_LINE_BYTES};
use crate::{
    Error,
    simulation::{
        entity::screen_run::{Row, ScreenJournalSeal, ScreenRunSummary, ScreenSealKind},
        port::screen_run::Journal,
    },
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(crate) struct LocalJournal {
    destination: PathBuf,
    parent: File,
    temp: NamedTempFile,
    digest: Sha256,
    bytes: u64,
}

fn line<T: Serialize>(value: &T) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| Error::ScreenJournalStorage)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_LINE_BYTES {
        return Err(Error::ScreenJournalLimit);
    }
    Ok(bytes)
}

fn bounded_total(previous: u64, added: usize) -> Result<u64, Error> {
    previous
        .checked_add(added as u64)
        .filter(|&n| n <= MAX_JOURNAL_BYTES)
        .ok_or(Error::ScreenJournalLimit)
}

impl LocalJournal {
    pub(crate) fn new(destination: &Path) -> Result<Self, Error> {
        match fs::symlink_metadata(destination) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err(Error::ScreenJournalStorage),
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let directory = File::open(parent).map_err(|_| Error::ScreenJournalStorage)?;
        if !directory
            .metadata()
            .map_err(|_| Error::ScreenJournalStorage)?
            .is_dir()
        {
            return Err(Error::ScreenJournalStorage);
        }
        let temp = tempfile::Builder::new()
            .prefix(".screen-pending-")
            .tempfile_in(parent)
            .map_err(|_| Error::ScreenJournalStorage)?;
        Ok(Self {
            destination: destination.into(),
            parent: directory,
            temp,
            digest: Sha256::new(),
            bytes: 0,
        })
    }
}

impl Journal for LocalJournal {
    fn append(&mut self, row: Row<'_>) -> Result<(), Error> {
        let bytes = line(&row)?;
        let total = bounded_total(self.bytes, bytes.len())?;
        self.temp
            .write_all(&bytes)
            .map_err(|_| Error::ScreenJournalStorage)?;
        self.digest.update(&bytes);
        self.bytes = total;
        Ok(())
    }

    fn seal(mut self, summary: ScreenRunSummary) -> Result<ScreenJournalSeal, Error> {
        let seal = ScreenJournalSeal {
            kind: ScreenSealKind::Seal,
            summary,
            prefix_sha256: hex::encode(self.digest.finalize()),
        };
        let footer = line(&seal)?;
        bounded_total(self.bytes, footer.len())?;
        self.temp
            .write_all(&footer)
            .map_err(|_| Error::ScreenJournalStorage)?;
        self.temp
            .as_file()
            .sync_all()
            .map_err(|_| Error::ScreenJournalStorage)?;
        self.temp
            .persist_noclobber(&self.destination)
            .map_err(|_| Error::ScreenJournalStorage)?;
        self.parent
            .sync_all()
            .map_err(|_| Error::ScreenJournalStorage)?;
        Ok(seal)
    }
}
