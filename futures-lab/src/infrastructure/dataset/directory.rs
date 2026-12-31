use crate::Error;
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(super) struct Directory {
    path: PathBuf,
    file: File,
}

impl Directory {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let meta = fs::symlink_metadata(path).map_err(|_| Error::DatasetStorage)?;
        if !meta.is_dir() {
            return Err(Error::DatasetStorage);
        }
        let file = File::open(path).map_err(|_| Error::DatasetStorage)?;
        let observed = file.metadata().map_err(|_| Error::DatasetStorage)?;
        if observed.dev() != meta.dev() || observed.ino() != meta.ino() {
            return Err(Error::DatasetStorage);
        }
        let dir = Self {
            path: path.into(),
            file,
        };
        dir.check()?;
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn check(&self) -> Result<(), Error> {
        let expected = self.file.metadata().map_err(|_| Error::DatasetStorage)?;
        let actual = fs::symlink_metadata(&self.path).map_err(|_| Error::DatasetStorage)?;
        if !actual.is_dir() || expected.dev() != actual.dev() || expected.ino() != actual.ino() {
            return Err(Error::DatasetStorage);
        }
        Ok(())
    }

    pub fn sync(&self) -> Result<(), Error> {
        self.check()?;
        self.file.sync_all().map_err(|_| Error::DatasetStorage)
    }
}
