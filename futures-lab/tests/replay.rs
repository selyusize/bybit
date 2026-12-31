use futures_lab::{
    DatasetAvailability, DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind,
    DatasetSpec, read_dataset, replay_dataset, seal_dataset,
};
use serde_json::json;

const START: u64 = 1_734_307_200_000;
const PARTITION: DatasetPartition = DatasetPartition::Preparation;

fn dataset(rows: Vec<DatasetRecord>) -> (tempfile::TempDir, futures_lab::DatasetRef) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(PARTITION.path_name())).unwrap();
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition: PARTITION,
            data_class: DatasetClass::Fixture,
            availability_model: DatasetAvailability::SyntheticFixture,
            start_ms: START,
            end_exclusive_ms: START + 3_600_000,
            exclusions: vec![],
        },
        rows.into_iter().map(Ok),
    )
    .unwrap();
    (dir, pin)
}

fn event(source: &str, sequence: u64, effective: u64, available: u64) -> DatasetRecord {
    DatasetRecord {
        source_ref: source.into(),
        source_sha256: "a".repeat(64),
        sequence,
        symbol: "BTCUSDT".into(),
        kind: DatasetRecordKind::MarketEvent,
        start_ms: START + effective,
        effective_at_ms: START + effective,
        available_at_ms: START + available,
        payload: json!({"price":"100", "trade_id":sequence.to_string()}),
    }
}

#[test]
fn future_suffix_cannot_change_prefix() {
    let a = event("a", 1, 1, 2);
    let b = event("a", 2, 2, 3);
    let c = event("a", 3, 3, 4);
    let (left, left_pin) = dataset(vec![a.clone(), b.clone(), c]);
    let (right, right_pin) = dataset(vec![event("z", 1, 0, 9), b, a]);
    assert_ne!(left_pin, right_pin);
    let left = read_dataset(left.path(), &left_pin).unwrap();
    let right = read_dataset(right.path(), &right_pin).unwrap();
    let earlier = replay_dataset(&left, None, || START + 3).unwrap();
    let changed = replay_dataset(&right, None, || START + 3).unwrap();
    assert_eq!(earlier.entries.len(), 2);
    assert_eq!(
        serde_json::to_vec(&earlier.entries).unwrap(),
        serde_json::to_vec(&changed.entries).unwrap()
    );
    assert_eq!(
        earlier.checkpoint.journal_sha256,
        changed.checkpoint.journal_sha256
    );
    let complete = replay_dataset(&left, None, || START + 4).unwrap();
    assert_eq!(earlier.entries, complete.entries[..2]);
}

#[test]
fn restored_checkpoint_matches_continuous_replay() {
    let (dir, pin) = dataset(vec![
        event("a", 4, 1, 10),
        event("b", 1, 3, 5),
        event("a", 2, 2, 5),
        event("a", 1, 1, 3),
        event("a", 3, 6, 8),
    ]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let continuous = replay_dataset(&verified, None, || START + 10).unwrap();
    let first = replay_dataset(&verified, None, || START + 5).unwrap();
    assert_eq!(first.checkpoint.consumed, 3);
    let path = dir.path().join("checkpoint.json");
    std::fs::write(&path, serde_json::to_vec(&first.checkpoint).unwrap()).unwrap();
    let mut entries = first.entries;
    drop(verified);

    let restored: futures_lab::ReplayCheckpoint =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let repeated = replay_dataset(&verified, Some(&restored), || START + 5).unwrap();
    assert!(repeated.entries.is_empty());
    assert_eq!(repeated.checkpoint, restored);
    let second = replay_dataset(&verified, Some(&restored), || START + 10).unwrap();
    entries.extend(second.entries);
    assert_eq!(entries, continuous.entries);
    assert_eq!(second.checkpoint, continuous.checkpoint);
    assert!(!second.execution_ready);
}

#[test]
fn equal_availability_uses_source_then_sequence_and_marks_unknown_order() {
    use futures_lab::{ReplayDecision, ReplayTie};
    let rows = vec![
        event("b", 2, 1, 6),
        event("a", 3, 3, 6),
        event("b", 1, 2, 6),
        event("a", 1, 4, 6),
        event("a", 2, 4, 7),
    ];
    let (one, pin1) = dataset(rows.clone());
    let (two, pin2) = dataset(rows.into_iter().rev().collect());
    let one = read_dataset(one.path(), &pin1).unwrap();
    let two = read_dataset(two.path(), &pin2).unwrap();
    let left = replay_dataset(&one, None, || START + 7).unwrap();
    let right = replay_dataset(&two, None, || START + 7).unwrap();
    assert_eq!(left.entries, right.entries);
    assert_eq!(
        left.entries
            .iter()
            .map(|e| (e.row.record.source_ref.as_str(), e.row.record.sequence))
            .collect::<Vec<_>>(),
        vec![("a", 1), ("a", 3), ("b", 1), ("b", 2), ("a", 2)]
    );
    for entry in &left.entries[..4] {
        assert_eq!(entry.row.tie, ReplayTie::CrossSourceUnknown);
        assert_eq!(entry.row.decision, ReplayDecision::AmbiguousOrderNoAction);
        assert!(!entry.row.late_effective);
        assert_eq!(entry.row.decision_at_ms, START + 6);
    }
    assert_eq!(left.entries[4].row.tie, ReplayTie::SingleSourceSequence);
    assert_eq!(left.entries[4].row.decision, ReplayDecision::ObserveOnly);
}

#[test]
fn one_source_uses_sequence_only_for_equal_availability() {
    use futures_lab::{ReplayDecision, ReplayTie};
    let (dir, pin) = dataset(vec![
        event("a", 1, 1, 8),
        event("a", 3, 2, 5),
        event("a", 2, 4, 5),
    ]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let report = replay_dataset(&verified, None, || START + 8).unwrap();
    assert_eq!(
        report
            .entries
            .iter()
            .map(|e| e.row.record.sequence)
            .collect::<Vec<_>>(),
        vec![2, 3, 1]
    );
    assert!(
        report
            .entries
            .iter()
            .all(|e| e.row.tie == ReplayTie::SingleSourceSequence)
    );
    assert!(!report.entries[0].row.late_effective);
    for entry in &report.entries[1..] {
        assert!(entry.row.late_effective);
        assert_eq!(
            entry.row.decision,
            ReplayDecision::LateObservationNoRevision
        );
    }
}

#[test]
fn late_record_does_not_change_existing_decisions_and_future_effective_is_not_applied() {
    use futures_lab::{DatasetRecordKind, ReplayDecision};
    let mut terms = event("terms", 1, 15, 2);
    terms.kind = DatasetRecordKind::FeeTerms;
    let (dir, pin) = dataset(vec![
        event("a", 1, 4, 5),
        event("a", 2, 1, 7),
        terms,
        event("a", 3, 6, 8),
    ]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let before = replay_dataset(&verified, None, || START + 5).unwrap();
    assert_eq!(
        before.entries[0].row.decision,
        ReplayDecision::NotYetEffectiveNoAction
    );
    let after = replay_dataset(&verified, None, || START + 8).unwrap();
    assert_eq!(before.entries, after.entries[..2]);
    assert_eq!(
        after.entries[2].row.decision,
        ReplayDecision::LateObservationNoRevision
    );
    assert_eq!(after.entries[2].row.decision_at_ms, START + 7);
    assert_eq!(after.entries[3].row.decision, ReplayDecision::ObserveOnly);
}

#[test]
fn checkpoint_rejects_bad_pin_position_version_and_prefix_hash() {
    use futures_lab::Error;
    let (dir, pin) = dataset(vec![event("a", 1, 1, 2), event("a", 2, 2, 3)]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let first = replay_dataset(&verified, None, || START + 2).unwrap();
    let mut bad = first.checkpoint.clone();
    bad.reference.manifest_sha256 = "b".repeat(64);
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 3),
        Err(Error::ReplayCheckpoint)
    ));
    bad = first.checkpoint.clone();
    bad.consumed = 0;
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 3),
        Err(Error::ReplayCheckpoint)
    ));
    bad = first.checkpoint.clone();
    bad.version = 2;
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 3),
        Err(Error::ReplayCheckpoint)
    ));
    bad = first.checkpoint.clone();
    bad.as_of_ms = START + 3;
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 3),
        Err(Error::ReplayCheckpoint)
    ));
    bad = first.checkpoint.clone();
    bad.journal_sha256 = "0".repeat(64);
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 3),
        Err(Error::ReplayCheckpoint)
    ));
}

#[test]
fn clock_sampled_once_zero_and_regression_rejected_even_without_rows() {
    use futures_lab::Error;
    use std::cell::Cell;
    let (dir, pin) = dataset(vec![event("a", 1, 4, 5)]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let calls = Cell::new(0);
    let early = replay_dataset(&verified, None, || {
        calls.set(calls.get() + 1);
        START + 4
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert!(early.entries.is_empty());
    assert_eq!(early.checkpoint.consumed, 0);
    assert_eq!(early.checkpoint.journal_sha256, "0".repeat(64));
    assert!(matches!(
        replay_dataset(&verified, None, || 0),
        Err(Error::ReplayClock)
    ));
    assert!(matches!(
        replay_dataset(&verified, Some(&early.checkpoint), || START + 3),
        Err(Error::ReplayClock)
    ));
    let mut bad = early.checkpoint.clone();
    bad.journal_sha256 = "1".repeat(64);
    assert!(matches!(
        replay_dataset(&verified, Some(&bad), || START + 5),
        Err(Error::ReplayCheckpoint)
    ));
    let later = replay_dataset(&verified, Some(&early.checkpoint), || START + 5).unwrap();
    assert_eq!(later.entries.len(), 1);
    assert_eq!(later.entries[0].row.decision_at_ms, START + 5);
}

#[test]
fn rest_receipt_is_not_historical_arrival() {
    use futures_lab::DatasetCoverage;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(PARTITION.path_name())).unwrap();
    let received = START + 700 * 86_400_000;
    let mut row = event("rest", 1, 1, 2);
    row.available_at_ms = received;
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition: PARTITION,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: START,
            end_exclusive_ms: START + 3_600_000,
            exclusions: vec![],
        },
        [Ok(row)],
    )
    .unwrap();
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let old = replay_dataset(&verified, None, || START + 3_600_000).unwrap();
    assert!(old.entries.is_empty());
    assert_eq!(old.data_class, DatasetClass::PublicHistorical);
    assert_eq!(old.availability_model, DatasetAvailability::RestReceipt);
    assert_eq!(old.coverage, DatasetCoverage::Unassessed);
    assert!(!old.execution_ready);
    let new = replay_dataset(&verified, Some(&old.checkpoint), || received).unwrap();
    assert_eq!(new.entries.len(), 1);
    assert_eq!(new.entries[0].row.decision_at_ms, received);
    assert_eq!(
        new.entries[0].row.availability_model,
        DatasetAvailability::RestReceipt
    );
    assert_eq!(new.entries[0].row.coverage, DatasetCoverage::Unassessed);
    assert!(!new.execution_ready);
}

#[test]
fn independent_process_resumes_same_journal() {
    const CHILD: &str = "FUTURES_LAB_REPLAY_TEST_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = std::path::PathBuf::from(path);
        let pin: futures_lab::DatasetRef =
            serde_json::from_slice(&std::fs::read(path.join("pin.json")).unwrap()).unwrap();
        let checkpoint: futures_lab::ReplayCheckpoint =
            serde_json::from_slice(&std::fs::read(path.join("checkpoint.json")).unwrap()).unwrap();
        let verified = read_dataset(&path, &pin).unwrap();
        let report = replay_dataset(&verified, Some(&checkpoint), || START + 10).unwrap();
        std::fs::write(
            path.join("resumed.json"),
            serde_json::to_vec(&report).unwrap(),
        )
        .unwrap();
        return;
    }
    let (dir, pin) = dataset(vec![
        event("a", 1, 4, 5),
        event("b", 1, 1, 5),
        event("a", 2, 1, 6),
        event("a", 3, 5, 10),
    ]);
    let verified = read_dataset(dir.path(), &pin).unwrap();
    let continuous = replay_dataset(&verified, None, || START + 10).unwrap();
    let first = replay_dataset(&verified, None, || START + 5).unwrap();
    std::fs::write(
        dir.path().join("pin.json"),
        serde_json::to_vec(&pin).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("checkpoint.json"),
        serde_json::to_vec(&first.checkpoint).unwrap(),
    )
    .unwrap();
    drop(verified);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env(CHILD, dir.path())
        .args(["--exact", "independent_process_resumes_same_journal"])
        .status()
        .unwrap();
    assert!(status.success());
    let resumed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("resumed.json")).unwrap()).unwrap();
    assert_eq!(
        resumed["entries"],
        serde_json::to_value(&continuous.entries[first.entries.len()..]).unwrap()
    );
    assert_eq!(
        resumed["checkpoint"],
        serde_json::to_value(&continuous.checkpoint).unwrap()
    );
}
