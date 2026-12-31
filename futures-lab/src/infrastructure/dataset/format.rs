use crate::{
    Error,
    simulation::entity::dataset::{
        DatasetManifest, DatasetRecord, DatasetSource, DatasetSpec, SegmentManifest, valid_sha256,
    },
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fs::{self, File},
    io::{Cursor, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

pub(super) const MAX_RECORD_BYTES: usize = 256 * 1024;
pub(super) const MAX_SEGMENT_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_COMPRESSED_BYTES: usize = MAX_SEGMENT_BYTES + 1024 * 1024;
pub(super) const MAX_SEGMENT_ROWS: u64 = 4096;
const MAX_RECORDS: u64 = 100_000;
const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SOURCES: usize = 16_384;
const MAX_SEGMENTS: usize = 256;
pub(super) const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn segment_name(index: usize) -> String {
    format!("segment-{index:06}.ndjson.zst")
}

pub(super) struct Accumulator {
    pub rows: u64,
    pub bytes: u64,
    hash: Sha256,
    sources: BTreeMap<String, String>,
    keys: BTreeSet<(String, u64)>,
}

impl Accumulator {
    pub fn new() -> Self {
        Self {
            rows: 0,
            bytes: 0,
            hash: Sha256::new(),
            sources: BTreeMap::new(),
            keys: BTreeSet::new(),
        }
    }

    pub fn add(
        &mut self,
        spec: &DatasetSpec,
        row: &DatasetRecord,
        line: &[u8],
    ) -> Result<(), Error> {
        row.validate(spec)?;
        if line.len() > MAX_RECORD_BYTES
            || self.rows >= MAX_RECORDS
            || self.bytes.saturating_add(line.len() as u64) > MAX_TOTAL_BYTES
        {
            return Err(Error::DatasetLimit);
        }
        if !self.keys.insert((row.source_ref.clone(), row.sequence)) {
            return Err(Error::InvalidDataset);
        }
        match self.sources.entry(row.source_ref.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(row.source_sha256.clone());
            }
            Entry::Occupied(slot) if slot.get() == &row.source_sha256 => {}
            Entry::Occupied(_) => return Err(Error::InvalidDataset),
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(Error::DatasetLimit);
        }
        self.rows += 1;
        self.bytes += line.len() as u64;
        self.hash.update(line);
        Ok(())
    }

    pub fn finish(self, spec: DatasetSpec, segments: Vec<SegmentManifest>) -> DatasetManifest {
        DatasetManifest {
            version: 1,
            experiment_id: "F1-001".into(),
            coverage: spec.coverage(),
            spec,
            record_count: self.rows,
            uncompressed_bytes: self.bytes,
            data_sha256: hex::encode(self.hash.finalize()),
            sources: self
                .sources
                .into_iter()
                .map(|(source_ref, sha256)| DatasetSource { source_ref, sha256 })
                .collect(),
            segments,
        }
    }
}

struct LimitedLine {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl Write for LimitedLine {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > MAX_RECORD_BYTES - 1 - self.bytes.len() {
            self.exceeded = true;
            return Err(std::io::Error::other("dataset line limit"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn record_line(row: &DatasetRecord) -> Result<Vec<u8>, Error> {
    let mut line = LimitedLine {
        bytes: Vec::new(),
        exceeded: false,
    };
    if serde_json::to_writer(&mut line, row).is_err() {
        return Err(if line.exceeded {
            Error::DatasetLimit
        } else {
            Error::InvalidDataset
        });
    }
    line.bytes.push(b'\n');
    Ok(line.bytes)
}

pub(super) fn write_sync(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = File::create_new(path).map_err(|_| Error::DatasetStorage)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| Error::DatasetStorage)
}

pub(super) fn read_bounded(path: &Path, cap: usize) -> Result<Vec<u8>, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::DatasetIntegrity)?;
    if !meta.is_file() || meta.len() > cap as u64 {
        return Err(Error::DatasetIntegrity);
    }
    let file = File::open(path).map_err(|_| Error::DatasetIntegrity)?;
    let observed = file.metadata().map_err(|_| Error::DatasetIntegrity)?;
    if observed.dev() != meta.dev() || observed.ino() != meta.ino() || observed.len() != meta.len()
    {
        return Err(Error::DatasetIntegrity);
    }
    let mut bytes = Vec::new();
    file.take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::DatasetIntegrity)?;
    if bytes.len() > cap || bytes.len() as u64 != meta.len() {
        return Err(Error::DatasetIntegrity);
    }
    Ok(bytes)
}

pub(super) fn write_segment(
    dir: &Path,
    index: usize,
    first: u64,
    rows: u64,
    plain: &[u8],
) -> Result<SegmentManifest, Error> {
    if index >= MAX_SEGMENTS
        || rows == 0
        || rows > MAX_SEGMENT_ROWS
        || plain.is_empty()
        || plain.len() > MAX_SEGMENT_BYTES
    {
        return Err(Error::DatasetLimit);
    }
    let compressed =
        zstd::stream::encode_all(Cursor::new(plain), 3).map_err(|_| Error::DatasetStorage)?;
    if compressed.len() > MAX_COMPRESSED_BYTES {
        return Err(Error::DatasetLimit);
    }
    let file = segment_name(index);
    write_sync(&dir.join(&file), &compressed)?;
    Ok(SegmentManifest {
        file,
        first_ordinal: first,
        last_ordinal: first + rows - 1,
        rows,
        uncompressed_bytes: plain.len() as u64,
        compressed_bytes: compressed.len() as u64,
        uncompressed_sha256: digest(plain),
        compressed_sha256: digest(&compressed),
    })
}

pub(super) fn validate_manifest(manifest: &DatasetManifest) -> Result<(), Error> {
    manifest
        .spec
        .validate()
        .map_err(|_| Error::DatasetIntegrity)?;
    if manifest.version != 1
        || manifest.experiment_id != "F1-001"
        || manifest.coverage != manifest.spec.coverage()
        || manifest.record_count == 0
        || manifest.record_count > MAX_RECORDS
        || manifest.uncompressed_bytes == 0
        || manifest.uncompressed_bytes > MAX_TOTAL_BYTES
        || manifest.segments.is_empty()
        || manifest.segments.len() > MAX_SEGMENTS
        || manifest.sources.is_empty()
        || manifest.sources.len() > MAX_SOURCES
        || !valid_sha256(&manifest.data_sha256)
    {
        return Err(Error::DatasetIntegrity);
    }
    let mut previous = "";
    for source in &manifest.sources {
        if source.source_ref.as_str() <= previous
            || source.source_ref.len() > 256
            || !source
                .source_ref
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
            || !valid_sha256(&source.sha256)
        {
            return Err(Error::DatasetIntegrity);
        }
        previous = &source.source_ref;
    }
    let mut rows = 0u64;
    let mut bytes = 0u64;
    for (index, segment) in manifest.segments.iter().enumerate() {
        if segment.file != segment_name(index)
            || segment.rows == 0
            || segment.rows > MAX_SEGMENT_ROWS
            || segment.first_ordinal != rows + 1
            || segment.last_ordinal != rows + segment.rows
            || segment.uncompressed_bytes == 0
            || segment.uncompressed_bytes > MAX_SEGMENT_BYTES as u64
            || segment.compressed_bytes == 0
            || segment.compressed_bytes > MAX_COMPRESSED_BYTES as u64
            || !valid_sha256(&segment.compressed_sha256)
            || !valid_sha256(&segment.uncompressed_sha256)
        {
            return Err(Error::DatasetIntegrity);
        }
        rows += segment.rows;
        bytes += segment.uncompressed_bytes;
    }
    if rows != manifest.record_count || bytes != manifest.uncompressed_bytes {
        return Err(Error::DatasetIntegrity);
    }
    Ok(())
}

pub(super) fn verify_payloads(
    dir: &Path,
    manifest: &DatasetManifest,
    decode: bool,
    collect: bool,
) -> Result<Vec<DatasetRecord>, Error> {
    validate_manifest(manifest)?;
    let mut summary = Accumulator::new();
    let mut records = Vec::new();
    for segment in &manifest.segments {
        let compressed = read_bounded(&dir.join(&segment.file), MAX_COMPRESSED_BYTES)?;
        if compressed.len() as u64 != segment.compressed_bytes
            || digest(&compressed) != segment.compressed_sha256
        {
            return Err(Error::DatasetIntegrity);
        }
        if !decode {
            continue;
        }
        let mut decoder = zstd::stream::read::Decoder::new(Cursor::new(compressed))
            .map_err(|_| Error::DatasetIntegrity)?;
        decoder
            .window_log_max(24)
            .map_err(|_| Error::DatasetIntegrity)?;
        let mut plain = Vec::new();
        decoder
            .take(segment.uncompressed_bytes + 1)
            .read_to_end(&mut plain)
            .map_err(|_| Error::DatasetIntegrity)?;
        if plain.len() as u64 != segment.uncompressed_bytes
            || digest(&plain) != segment.uncompressed_sha256
            || !plain.ends_with(b"\n")
        {
            return Err(Error::DatasetIntegrity);
        }
        let mut count = 0u64;
        for line in plain.split_inclusive(|&byte| byte == b'\n') {
            if line.len() > MAX_RECORD_BYTES || line.len() <= 1 || !line.ends_with(b"\n") {
                return Err(Error::DatasetIntegrity);
            }
            let row: DatasetRecord =
                serde_json::from_slice(line).map_err(|_| Error::DatasetIntegrity)?;
            row.validate(&manifest.spec)
                .map_err(|_| Error::DatasetIntegrity)?;
            if record_line(&row).map_err(|_| Error::DatasetIntegrity)? != line {
                return Err(Error::DatasetIntegrity);
            }
            summary
                .add(&manifest.spec, &row, line)
                .map_err(|_| Error::DatasetIntegrity)?;
            count += 1;
            if collect {
                records.push(row);
            }
        }
        if count != segment.rows {
            return Err(Error::DatasetIntegrity);
        }
    }
    if decode {
        let actual = summary.finish(manifest.spec.clone(), manifest.segments.clone());
        if actual != *manifest {
            return Err(Error::DatasetIntegrity);
        }
    }
    Ok(records)
}
