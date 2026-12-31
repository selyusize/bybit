use futures_lab::{
    DatasetAvailability, DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind,
    DatasetSpec, Error, read_dataset, seal_dataset, verify_dataset,
};
use serde_json::json;
use std::path::Path;

const PREP: u64 = 1_734_307_200_000;
const HOUR: u64 = 3_600_000;

fn spec(partition: DatasetPartition, start: u64) -> DatasetSpec {
    DatasetSpec {
        partition,
        data_class: DatasetClass::Fixture,
        availability_model: DatasetAvailability::SyntheticFixture,
        start_ms: start,
        end_exclusive_ms: start + 24 * HOUR,
        exclusions: vec![],
    }
}

fn record(start: u64, sequence: u64) -> DatasetRecord {
    DatasetRecord {
        source_ref: "fixture:receipt-1".into(),
        source_sha256: "a".repeat(64),
        sequence,
        symbol: "BTCUSDT".into(),
        kind: DatasetRecordKind::ContractCandle,
        start_ms: start,
        effective_at_ms: start + HOUR,
        available_at_ms: start + HOUR + 1,
        payload: json!({"open":"100","high":"101","low":"99","close":"100","volume_base":"2.5","turnover_quote":"250"}),
    }
}

fn prepare(root: &Path, partition: DatasetPartition) {
    std::fs::create_dir(root.join(partition.path_name())).unwrap();
}

#[test]
fn changed_segment_invalidates_run() {
    let root = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Preparation;
    prepare(root.path(), partition);
    let pin = seal_dataset(
        root.path(),
        spec(partition, PREP),
        [Ok(record(PREP, 1)), Ok(record(PREP + HOUR, 2))],
    )
    .unwrap();
    let manifest = verify_dataset(root.path(), &pin).unwrap();
    let read = read_dataset(root.path(), &pin).unwrap();
    assert_eq!(manifest.record_count, 2);
    assert_eq!(read.records().len(), 2);
    assert_eq!(read.manifest(), &manifest);
    assert_eq!(read.reference(), &pin);
    let segment = root
        .path()
        .join(partition.path_name())
        .join(&pin.manifest_sha256)
        .join(&manifest.segments[0].file);
    let mut bytes = std::fs::read(&segment).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
    assert!(matches!(
        read_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
}

fn market_event(sequence: u64) -> DatasetRecord {
    let mut row = record(PREP, sequence);
    row.kind = DatasetRecordKind::MarketEvent;
    row.start_ms = PREP + sequence;
    row.effective_at_ms = row.start_ms;
    row.available_at_ms = row.start_ms + 1;
    row.payload = json!({"trade_id":sequence.to_string(),"price":"100","qty":"0.001"});
    row
}

fn directory(root: &Path, pin: &futures_lab::DatasetRef) -> std::path::PathBuf {
    root.join(pin.partition.path_name())
        .join(&pin.manifest_sha256)
}

#[test]
fn same_source_has_deterministic_hash_and_multiple_segments() {
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Preparation;
    prepare(left.path(), partition);
    prepare(right.path(), partition);
    let rows: Vec<_> = (1..=4097).map(market_event).collect();
    let a = seal_dataset(
        left.path(),
        spec(partition, PREP),
        rows.iter().cloned().map(Ok),
    )
    .unwrap();
    let b = seal_dataset(
        right.path(),
        spec(partition, PREP),
        rows.iter().cloned().map(Ok),
    )
    .unwrap();
    assert_eq!(a, b);
    let manifest = verify_dataset(left.path(), &a).unwrap();
    assert_eq!(manifest.record_count, 4097);
    assert_eq!(manifest.segments.len(), 2);
    assert_eq!(manifest.segments[0].rows, 4096);
    assert_eq!(manifest.segments[1].first_ordinal, 4097);
    assert_eq!(manifest.coverage, futures_lab::DatasetCoverage::FixtureOnly);
    assert_eq!(verify_dataset(right.path(), &b).unwrap(), manifest);
    assert_eq!(
        std::fs::read(directory(left.path(), &a).join("manifest.json")).unwrap(),
        std::fs::read(directory(right.path(), &b).join("manifest.json")).unwrap()
    );
    assert_eq!(read_dataset(left.path(), &a).unwrap().records(), rows);
    let repeated = seal_dataset(
        left.path(),
        spec(partition, PREP),
        rows.iter().cloned().map(Ok),
    )
    .unwrap();
    assert_eq!(repeated, a);
    let reversed = seal_dataset(
        right.path(),
        spec(partition, PREP),
        rows.iter().rev().cloned().map(Ok),
    )
    .unwrap();
    assert_ne!(reversed, a);
    assert_ne!(
        verify_dataset(right.path(), &reversed).unwrap().data_sha256,
        manifest.data_sha256
    );
}

#[test]
fn abrupt_writer_leaves_only_pending_segments() {
    const CHILD: &str = "FUTURES_LAB_T07_ABRUPT_WRITER_ROOT";
    if let Some(path) = std::env::var_os(CHILD) {
        let rows = (1..=4100).map(|n| {
            if n == 4098 {
                std::process::exit(77);
            }
            Ok(market_event(n))
        });
        let result = seal_dataset(
            Path::new(&path),
            spec(DatasetPartition::Preparation, PREP),
            rows,
        );
        panic!("child did not reach simulated interruption: {result:?}");
    }
    let root = tempfile::tempdir().unwrap();
    prepare(root.path(), DatasetPartition::Preparation);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "abrupt_writer_leaves_only_pending_segments",
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD, root.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(77), "{:?}", output);
    let part = root.path().join("preparation");
    let paths: Vec<_> = std::fs::read_dir(part)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 1);
    assert!(
        paths[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".pending-")
    );
    assert!(paths[0].join("segment-000000.ndjson.zst").is_file());
    assert!(!paths[0].join("manifest.json").exists());
    let fake = futures_lab::DatasetRef {
        partition: DatasetPartition::Preparation,
        manifest_sha256: "0".repeat(64),
    };
    assert!(matches!(
        verify_dataset(root.path(), &fake),
        Err(Error::DatasetIntegrity)
    ));
}

#[test]
fn source_error_and_incomplete_installation_never_become_ready() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    prepare(root.path(), part);
    assert!(matches!(
        seal_dataset(
            root.path(),
            spec(part, PREP),
            [Ok(record(PREP, 1)), Err(Error::MarketTransport)]
        ),
        Err(Error::MarketTransport)
    ));
    assert_eq!(
        std::fs::read_dir(root.path().join(part.path_name()))
            .unwrap()
            .count(),
        0
    );
    let pin = seal_dataset(root.path(), spec(part, PREP), [Ok(record(PREP, 1))]).unwrap();
    let path = directory(root.path(), &pin);
    let segment = path.join("segment-000000.ndjson.zst");
    let prior = std::fs::read(&segment).unwrap();
    std::fs::remove_file(path.join("manifest.json")).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
    assert!(matches!(
        seal_dataset(root.path(), spec(part, PREP), [Ok(record(PREP, 1))]),
        Err(Error::DatasetIntegrity)
    ));
    assert_eq!(std::fs::read(segment).unwrap(), prior);
    assert!(!path.join("manifest.json").exists());
}

#[test]
fn manifest_is_pinned_and_plain_hash_independently_verified() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    prepare(root.path(), part);
    let pin = seal_dataset(root.path(), spec(part, PREP), [Ok(record(PREP, 1))]).unwrap();
    let mut manifest = verify_dataset(root.path(), &pin).unwrap();
    let path = directory(root.path(), &pin);
    let saved = std::fs::read(path.join("manifest.json")).unwrap();
    let mut modified = saved.clone();
    modified.push(b'\n');
    std::fs::write(path.join("manifest.json"), modified).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
    std::fs::write(path.join("manifest.json"), saved).unwrap();
    let mut other = record(PREP, 1);
    other.payload["open"] = json!("101");
    let mut line = serde_json::to_vec(&other).unwrap();
    line.push(b'\n');
    let compressed = zstd::stream::encode_all(line.as_slice(), 3).unwrap();
    manifest.segments[0].compressed_bytes = compressed.len() as u64;
    manifest.segments[0].compressed_sha256 = hex::encode(Sha256::digest(&compressed));
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let forged = futures_lab::DatasetRef {
        partition: part,
        manifest_sha256: hex::encode(Sha256::digest(&bytes)),
    };
    let forged_path = directory(root.path(), &forged);
    std::fs::create_dir(&forged_path).unwrap();
    std::fs::write(forged_path.join("manifest.json"), bytes).unwrap();
    std::fs::write(forged_path.join("segment-000000.ndjson.zst"), compressed).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &forged),
        Err(Error::DatasetIntegrity)
    ));
    assert!(matches!(
        read_dataset(root.path(), &forged),
        Err(Error::DatasetIntegrity)
    ));
}

#[test]
fn sealed_control_is_technical_only_and_cannot_be_relabelled() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::SealedControl;
    prepare(root.path(), part);
    prepare(root.path(), DatasetPartition::Preparation);
    let (start, _) = part.bounds();
    let pin = seal_dataset(root.path(), spec(part, start), [Ok(record(start, 1))]).unwrap();
    assert_eq!(verify_dataset(root.path(), &pin).unwrap().record_count, 1);
    assert!(matches!(
        read_dataset(root.path(), &pin),
        Err(Error::DatasetSealed)
    ));
    assert!(matches!(
        read_dataset(Path::new("/nonexistent"), &pin),
        Err(Error::DatasetSealed)
    ));
    assert!(matches!(
        seal_dataset(
            root.path(),
            spec(DatasetPartition::Preparation, start),
            [Ok(record(start, 1))]
        ),
        Err(Error::InvalidDataset)
    ));
    assert!(matches!(
        seal_dataset(
            root.path(),
            spec(DatasetPartition::Preparation, PREP),
            [Ok(record(start, 1))]
        ),
        Err(Error::InvalidDataset)
    ));
    let mislabeled = futures_lab::DatasetRef {
        partition: DatasetPartition::Preparation,
        manifest_sha256: pin.manifest_sha256.clone(),
    };
    let destination = directory(root.path(), &mislabeled);
    std::fs::create_dir(&destination).unwrap();
    for file in std::fs::read_dir(directory(root.path(), &pin)).unwrap() {
        let file = file.unwrap();
        std::fs::hard_link(file.path(), destination.join(file.file_name())).unwrap();
    }
    assert!(matches!(
        read_dataset(root.path(), &mislabeled),
        Err(Error::DatasetIntegrity)
    ));
    let segment = directory(root.path(), &pin).join("segment-000000.ndjson.zst");
    let mut bytes = std::fs::read(&segment).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
    assert!(matches!(
        read_dataset(root.path(), &pin),
        Err(Error::DatasetSealed)
    ));
}

#[test]
fn exclusions_and_conflicting_source_identities_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    prepare(root.path(), part);
    let mut request = spec(part, PREP);
    request.exclusions.push(futures_lab::DatasetRange {
        start_ms: PREP + HOUR,
        end_exclusive_ms: PREP + 2 * HOUR,
    });
    assert!(matches!(
        seal_dataset(root.path(), request, [Ok(record(PREP + HOUR, 1))]),
        Err(Error::InvalidDataset)
    ));
    assert!(matches!(
        seal_dataset(
            root.path(),
            spec(part, PREP),
            [Ok(record(PREP, 1)), Ok(record(PREP + HOUR, 1))]
        ),
        Err(Error::InvalidDataset)
    ));
    let mut conflict = record(PREP + HOUR, 2);
    conflict.source_sha256 = "b".repeat(64);
    assert!(matches!(
        seal_dataset(
            root.path(),
            spec(part, PREP),
            [Ok(record(PREP, 1)), Ok(conflict)]
        ),
        Err(Error::InvalidDataset)
    ));
    let mut invalid = record(PREP + 1, 1);
    invalid.source_sha256 = "not-a-digest".into();
    assert!(matches!(
        seal_dataset(root.path(), spec(part, PREP), [Ok(invalid)]),
        Err(Error::InvalidDataset)
    ));
    let mut wrong_class = spec(part, PREP);
    wrong_class.data_class = DatasetClass::PublicHistorical;
    assert!(matches!(
        seal_dataset(root.path(), wrong_class, [Ok(record(PREP, 1))]),
        Err(Error::InvalidDataset)
    ));
    assert_eq!(
        std::fs::read_dir(root.path().join(part.path_name()))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn missing_or_symlinked_storage_is_not_created_or_written() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    let missing = root.path().join("absent");
    assert!(matches!(
        seal_dataset(&missing, spec(part, PREP), [Ok(record(PREP, 1))]),
        Err(Error::DatasetStorage)
    ));
    assert!(!missing.exists());
    assert!(matches!(
        seal_dataset(root.path(), spec(part, PREP), [Ok(record(PREP, 1))]),
        Err(Error::DatasetStorage)
    ));
    assert!(!root.path().join(part.path_name()).exists());
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), root.path().join(part.path_name())).unwrap();
    assert!(matches!(
        seal_dataset(root.path(), spec(part, PREP), [Ok(record(PREP, 1))]),
        Err(Error::DatasetStorage)
    ));
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
}

#[test]
fn too_large_line_is_refused_before_any_manifest() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    prepare(root.path(), part);
    let mut big = record(PREP, 1);
    big.payload = json!({"left":"x".repeat(140_000),"right":"y".repeat(140_000)});
    assert!(matches!(
        seal_dataset(root.path(), spec(part, PREP), [Ok(big)]),
        Err(Error::DatasetLimit)
    ));
    assert_eq!(
        std::fs::read_dir(root.path().join("preparation"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn f1_partition_bounds_and_half_open_candle_boundary() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::Preparation;
    prepare(root.path(), part);
    let (start, end) = part.bounds();
    assert_eq!((start, end), (1_734_307_200_000, 1_765_756_800_000));
    let last = spec(part, end - DAY);
    let pin = seal_dataset(root.path(), last, [Ok(record(end - HOUR, 1))]).unwrap();
    assert_eq!(
        read_dataset(root.path(), &pin).unwrap().records()[0].effective_at_ms,
        end
    );
    let mut overlap = spec(part, end - DAY);
    overlap.end_exclusive_ms = end + HOUR;
    assert!(matches!(
        seal_dataset(root.path(), overlap, [Ok(record(end - HOUR, 1))]),
        Err(Error::InvalidDataset)
    ));
}

const DAY: u64 = 24 * HOUR;

#[test]
fn sealed_manifest_must_match_external_pin_even_for_valid_metadata() {
    let root = tempfile::tempdir().unwrap();
    let part = DatasetPartition::SealedControl;
    prepare(root.path(), part);
    let (start, _) = part.bounds();
    let pin = seal_dataset(root.path(), spec(part, start), [Ok(record(start, 1))]).unwrap();
    let mut manifest = verify_dataset(root.path(), &pin).unwrap();
    manifest.spec.exclusions.push(futures_lab::DatasetRange {
        start_ms: start + 2 * HOUR,
        end_exclusive_ms: start + 3 * HOUR,
    });
    let path = directory(root.path(), &pin).join("manifest.json");
    std::fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(matches!(
        verify_dataset(root.path(), &pin),
        Err(Error::DatasetIntegrity)
    ));
    assert!(matches!(
        read_dataset(root.path(), &pin),
        Err(Error::DatasetSealed)
    ));
}

#[test]
fn replaced_storage_stops_before_writing_into_replacement() {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("history");
    let detached = outer.path().join("detached");
    std::fs::create_dir(&root).unwrap();
    let part = DatasetPartition::Preparation;
    prepare(&root, part);
    let rows = (1..=2).map(|n| {
        if n == 2 {
            std::fs::rename(&root, &detached).unwrap();
            std::fs::create_dir(&root).unwrap();
            prepare(&root, part);
        }
        Ok(record(PREP + (n - 1) * HOUR, n))
    });
    let outcome = seal_dataset(&root, spec(part, PREP), rows);
    assert!(matches!(outcome, Err(Error::DatasetStorage)));
    assert_eq!(
        std::fs::read_dir(root.join(part.path_name()))
            .unwrap()
            .count(),
        0
    );
    for entry in std::fs::read_dir(detached.join(part.path_name())).unwrap() {
        let path = entry.unwrap().path();
        assert!(!path.join("manifest.json").exists());
    }
}
