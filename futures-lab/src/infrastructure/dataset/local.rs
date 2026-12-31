use super::{
    directory::Directory,
    format::{
        Accumulator, MAX_MANIFEST_BYTES, MAX_SEGMENT_BYTES, MAX_SEGMENT_ROWS, digest, read_bounded,
        record_line, validate_manifest, verify_payloads, write_segment, write_sync,
    },
};
use crate::{
    Error,
    simulation::{
        entity::dataset::{
            DatasetManifest, DatasetPartition, DatasetRecord, DatasetRef, DatasetSpec,
            VerifiedDataset,
        },
        port::dataset::Store,
    },
};
use std::{fs, path::Path};

const MANIFEST: &str = "manifest.json";

pub(crate) struct LocalStore<'a> {
    root: &'a Path,
}

impl<'a> LocalStore<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self { root }
    }

    fn directories(&self, partition: DatasetPartition) -> Result<(Directory, Directory), Error> {
        let root = Directory::open(self.root)?;
        let part = Directory::open(self.root.join(partition.path_name()).as_path())?;
        root.check()?;
        Ok((root, part))
    }

    fn load(
        &self,
        reference: &DatasetRef,
        collect: bool,
    ) -> Result<(DatasetManifest, Vec<DatasetRecord>), Error> {
        reference.validate()?;
        if collect && reference.partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        let (root, part) = self.directories(reference.partition)?;
        let dir = Directory::open(&part.path().join(&reference.manifest_sha256))
            .map_err(|_| Error::DatasetIntegrity)?;
        let bytes = read_bounded(&dir.path().join(MANIFEST), MAX_MANIFEST_BYTES)?;
        if digest(&bytes) != reference.manifest_sha256 {
            return Err(Error::DatasetIntegrity);
        }
        let manifest: DatasetManifest =
            serde_json::from_slice(&bytes).map_err(|_| Error::DatasetIntegrity)?;
        if manifest.spec.partition != reference.partition
            || serde_json::to_vec(&manifest).map_err(|_| Error::DatasetIntegrity)? != bytes
        {
            return Err(Error::DatasetIntegrity);
        }
        validate_manifest(&manifest)?;
        let records = verify_payloads(
            dir.path(),
            &manifest,
            reference.partition != DatasetPartition::SealedControl,
            collect,
        )?;
        root.check()?;
        part.check()?;
        dir.check()?;
        Ok((manifest, records))
    }
}

impl Store for LocalStore<'_> {
    fn seal<I>(&self, spec: DatasetSpec, records: I) -> Result<DatasetRef, Error>
    where
        I: IntoIterator<Item = Result<DatasetRecord, Error>>,
    {
        let (root, part) = self.directories(spec.partition)?;
        let temp = tempfile::Builder::new()
            .prefix(".pending-")
            .tempdir_in(part.path())
            .map_err(|_| Error::DatasetStorage)?;
        let temporary = Directory::open(temp.path())?;
        let mut summary = Accumulator::new();
        let mut segments = Vec::new();
        let mut plain = Vec::new();
        let mut segment_rows = 0u64;
        let mut first = 1u64;
        for row in records {
            root.check()?;
            part.check()?;
            temporary.check()?;
            let row = row?;
            row.validate(&spec)?;
            let line = record_line(&row)?;
            if segment_rows > 0
                && (segment_rows == MAX_SEGMENT_ROWS
                    || plain.len() + line.len() > MAX_SEGMENT_BYTES)
            {
                segments.push(write_segment(
                    temporary.path(),
                    segments.len(),
                    first,
                    segment_rows,
                    &plain,
                )?);
                plain.clear();
                segment_rows = 0;
                first = summary.rows + 1;
            }
            summary.add(&spec, &row, &line)?;
            plain.extend_from_slice(&line);
            segment_rows += 1;
        }
        if segment_rows > 0 {
            root.check()?;
            part.check()?;
            temporary.check()?;
            segments.push(write_segment(
                temporary.path(),
                segments.len(),
                first,
                segment_rows,
                &plain,
            )?);
        }
        if summary.rows == 0 {
            return Err(Error::InvalidDataset);
        }
        let manifest = summary.finish(spec, segments);
        validate_manifest(&manifest)?;
        let bytes = serde_json::to_vec(&manifest).map_err(|_| Error::InvalidDataset)?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::DatasetLimit);
        }
        let reference = DatasetRef {
            partition: manifest.spec.partition,
            manifest_sha256: digest(&bytes),
        };
        root.check()?;
        part.check()?;
        temporary.check()?;
        write_sync(&temporary.path().join(MANIFEST), &bytes)?;
        temporary.sync()?;
        let final_path = part.path().join(&reference.manifest_sha256);
        root.check()?;
        part.check()?;
        match fs::create_dir(&final_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let (existing, _) = self.load(&reference, false)?;
                if existing != manifest {
                    return Err(Error::DatasetIntegrity);
                }
                return Ok(reference);
            }
            Err(_) => return Err(Error::DatasetStorage),
        }
        let installed = Directory::open(&final_path)?;
        for segment in &manifest.segments {
            root.check()?;
            part.check()?;
            temporary.check()?;
            installed.check()?;
            fs::hard_link(
                temporary.path().join(&segment.file),
                installed.path().join(&segment.file),
            )
            .map_err(|_| Error::DatasetStorage)?;
        }
        // Validate the installed segments independently before the visible manifest exists.
        verify_payloads(installed.path(), &manifest, true, false)?;
        installed.sync()?;
        root.check()?;
        part.check()?;
        temporary.check()?;
        installed.check()?;
        fs::hard_link(
            temporary.path().join(MANIFEST),
            installed.path().join(MANIFEST),
        )
        .map_err(|_| Error::DatasetStorage)?;
        installed.sync()?;
        part.sync()?;
        root.check()?;
        Ok(reference)
    }

    fn verify(&self, reference: &DatasetRef) -> Result<DatasetManifest, Error> {
        self.load(reference, false).map(|(manifest, _)| manifest)
    }
    fn read(&self, reference: &DatasetRef) -> Result<VerifiedDataset, Error> {
        let (manifest, records) = self.load(reference, true)?;
        Ok(VerifiedDataset {
            reference: reference.clone(),
            manifest,
            records,
        })
    }
}
