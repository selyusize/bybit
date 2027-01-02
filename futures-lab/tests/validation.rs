use futures_lab::{
    DatasetAvailability, DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind,
    DatasetRef, DatasetSpec, Error, FoldEntryDecision, FoldEntryTiming, FoldExitTiming,
    FoldOutcomeDecision, FoldOutcomeTiming, FoldTimestamp, SelectionFold, read_selection_fold,
    seal_dataset,
};
use rust_decimal::Decimal;
use serde_json::json;

const HOUR: u64 = 3_600_000;
const WEEK: u64 = 168 * HOUR;
const DELAY: u64 = 2_000;

fn entry(close: u64) -> FoldEntryTiming {
    FoldEntryTiming {
        signal_close_ms: close,
        decision_at_ms: close + 100,
    }
}

fn stamp(effective_at_ms: u64, available_at_ms: u64) -> FoldTimestamp {
    FoldTimestamp {
        effective_at_ms,
        available_at_ms,
    }
}

#[test]
fn outcome_never_crosses_fold() {
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let end = fold.window().end_exclusive_ms;
    let close = end - WEEK - HOUR;
    let first = close + 350;
    let mut outcome = FoldOutcomeTiming {
        entry: entry(close),
        first_fill: stamp(first, first + 100),
        exit: Some(FoldExitTiming {
            last_fill: stamp(first + WEEK, first + WEEK + 100),
            reconciled_at_ms: first + WEEK + 200,
            outcome_available_at_ms: first + WEEK + 300,
            remaining_quantity: Decimal::ZERO,
        }),
    };
    assert_eq!(
        fold.assess_outcome(outcome).unwrap(),
        FoldOutcomeDecision::IncludedTimingOnly
    );
    outcome.exit.as_mut().unwrap().outcome_available_at_ms = end;
    assert_eq!(
        fold.assess_outcome(outcome).unwrap(),
        FoldOutcomeDecision::ExcludedCrossesBoundary
    );
    outcome.exit.as_mut().unwrap().outcome_available_at_ms = end - 1;
    assert_eq!(
        fold.assess_outcome(outcome).unwrap(),
        FoldOutcomeDecision::IncludedTimingOnly
    );
    outcome.exit.as_mut().unwrap().last_fill = stamp(end, end);
    outcome.exit.as_mut().unwrap().reconciled_at_ms = end;
    outcome.exit.as_mut().unwrap().outcome_available_at_ms = end;
    assert_eq!(
        fold.assess_outcome(outcome).unwrap(),
        FoldOutcomeDecision::ExcludedCrossesBoundary
    );
    outcome.exit = None;
    assert_eq!(
        fold.assess_outcome(outcome).unwrap(),
        FoldOutcomeDecision::ExcludedUnresolved
    );
}

#[test]
fn registered_fold_boundaries_and_embargo_are_fixed() {
    let partitions = [
        DatasetPartition::Preparation,
        DatasetPartition::Validation1,
        DatasetPartition::Validation2,
    ];
    let expected = [
        (1_734_307_200_000, 1_765_756_800_000, 52),
        (1_765_756_800_000, 1_773_619_200_000, 13),
        (1_773_619_200_000, 1_781_481_600_000, 13),
    ];
    for (partition, (start, end, weeks)) in partitions.into_iter().zip(expected) {
        let fold = SelectionFold::new(partition).unwrap();
        let w = fold.window();
        assert_eq!((w.start_ms, w.end_exclusive_ms), (start, end));
        assert_eq!(end - start, weeks * WEEK);
        assert_eq!(w.entry_end_exclusive_ms, end - WEEK - DELAY);
        assert_eq!(
            fold.assess_entry(entry(start)).unwrap(),
            FoldEntryDecision::WarmupOnly
        );
        assert_eq!(
            fold.assess_entry(entry(start + HOUR)).unwrap(),
            FoldEntryDecision::EligibleTimingOnly
        );
        assert_eq!(
            fold.assess_entry(entry(end - WEEK - HOUR)).unwrap(),
            FoldEntryDecision::EligibleTimingOnly
        );
        assert_eq!(
            fold.assess_entry(entry(end - WEEK)).unwrap(),
            FoldEntryDecision::Embargo
        );
        assert_eq!(
            fold.assess_entry(entry(end)).unwrap(),
            FoldEntryDecision::OutsideFold
        );
    }
    let (a, b) = DatasetPartition::SealedControl.bounds();
    assert_eq!(a, expected[2].1);
    assert_eq!(b - a, 26 * WEEK);
    assert!(matches!(
        SelectionFold::new(DatasetPartition::SealedControl),
        Err(Error::DatasetSealed)
    ));
}

#[test]
fn selection_cannot_read_later_or_sealed_fold_even_without_storage() {
    let root = tempfile::tempdir().unwrap();
    let fold = SelectionFold::new(DatasetPartition::Preparation).unwrap();
    for partition in [DatasetPartition::Validation1, DatasetPartition::Validation2] {
        let pin = DatasetRef {
            partition,
            manifest_sha256: "a".repeat(64),
        };
        assert!(matches!(
            read_selection_fold(root.path(), &fold, &pin),
            Err(Error::ValidationFoldMismatch)
        ));
    }
    let final_pin = DatasetRef {
        partition: DatasetPartition::SealedControl,
        manifest_sha256: "a".repeat(64),
    };
    assert!(matches!(
        read_selection_fold(root.path(), &fold, &final_pin),
        Err(Error::DatasetSealed)
    ));
}

#[test]
fn selection_reads_only_the_pinned_current_partition() {
    let root = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Validation1;
    let fold = SelectionFold::new(partition).unwrap();
    let start = fold.window().start_ms;
    std::fs::create_dir(root.path().join(partition.path_name())).unwrap();
    let pin = seal_dataset(
        root.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::Fixture,
            availability_model: DatasetAvailability::SyntheticFixture,
            start_ms: start,
            end_exclusive_ms: start + HOUR,
            exclusions: vec![],
        },
        [Ok(DatasetRecord {
            source_ref: "fixture:selection".into(),
            source_sha256: "b".repeat(64),
            sequence: 1,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::ContractCandle,
            start_ms: start,
            effective_at_ms: start + HOUR,
            available_at_ms: start + HOUR,
            payload: json!({"close":"100"}),
        })],
    )
    .unwrap();
    let result = read_selection_fold(root.path(), &fold, &pin).unwrap();
    assert_eq!(result.reference(), &pin);
    assert_eq!(result.records().len(), 1);
    let earlier = SelectionFold::new(DatasetPartition::Preparation).unwrap();
    assert!(matches!(
        read_selection_fold(root.path(), &earlier, &pin),
        Err(Error::ValidationFoldMismatch)
    ));
    let later = SelectionFold::new(DatasetPartition::Validation2).unwrap();
    assert!(matches!(
        read_selection_fold(root.path(), &later, &pin),
        Err(Error::ValidationFoldMismatch)
    ));
    let wrong = DatasetRef {
        partition,
        manifest_sha256: "c".repeat(64),
    };
    assert!(read_selection_fold(root.path(), &fold, &wrong).is_err());
}

#[test]
fn stale_and_noncausal_timing_is_not_an_outcome() {
    let fold = SelectionFold::new(DatasetPartition::Validation2).unwrap();
    let start = fold.window().start_ms;
    let signal = start + HOUR;
    assert!(matches!(
        fold.assess_entry(FoldEntryTiming {
            signal_close_ms: signal,
            decision_at_ms: signal - 1
        }),
        Err(Error::InvalidValidationTiming)
    ));
    assert!(matches!(
        fold.assess_entry(entry(signal + 1)),
        Err(Error::InvalidValidationTiming)
    ));
    assert_eq!(
        fold.assess_entry(FoldEntryTiming {
            signal_close_ms: signal,
            decision_at_ms: signal + DELAY
        })
        .unwrap(),
        FoldEntryDecision::Expired
    );
    let mut timing = FoldOutcomeTiming {
        entry: entry(signal),
        first_fill: stamp(signal + 99, signal + 150),
        exit: None,
    };
    assert!(matches!(
        fold.assess_outcome(timing),
        Err(Error::InvalidValidationTiming)
    ));
    timing.first_fill = stamp(signal + DELAY, signal + DELAY);
    assert_eq!(
        fold.assess_outcome(timing).unwrap(),
        FoldOutcomeDecision::ExcludedEntry(FoldEntryDecision::Expired)
    );
    timing.first_fill = stamp(signal + 150, signal + 150);
    timing.exit = Some(FoldExitTiming {
        last_fill: stamp(signal + 1000, signal + 1100),
        reconciled_at_ms: signal + 1050,
        outcome_available_at_ms: signal + 1200,
        remaining_quantity: Decimal::ZERO,
    });
    assert!(matches!(
        fold.assess_outcome(timing),
        Err(Error::InvalidValidationTiming)
    ));
    timing.exit.as_mut().unwrap().reconciled_at_ms = signal + 1100;
    timing.exit.as_mut().unwrap().outcome_available_at_ms = signal + 1099;
    assert!(matches!(
        fold.assess_outcome(timing),
        Err(Error::InvalidValidationTiming)
    ));
}

#[test]
fn partially_reconciled_exit_does_not_make_an_outcome() {
    let fold = SelectionFold::new(DatasetPartition::Preparation).unwrap();
    let signal = fold.window().start_ms + HOUR;
    let first = signal + 350;
    let mut timing = FoldOutcomeTiming {
        entry: entry(signal),
        first_fill: stamp(first, first + 100),
        exit: Some(FoldExitTiming {
            last_fill: stamp(first + HOUR, first + HOUR + 100),
            reconciled_at_ms: first + HOUR + 200,
            outcome_available_at_ms: first + HOUR + 300,
            remaining_quantity: Decimal::ONE,
        }),
    };
    assert_eq!(
        fold.assess_outcome(timing).unwrap(),
        FoldOutcomeDecision::ExcludedUnresolved
    );
    timing.exit.as_mut().unwrap().remaining_quantity = Decimal::ZERO;
    assert_eq!(
        fold.assess_outcome(timing).unwrap(),
        FoldOutcomeDecision::IncludedTimingOnly
    );
    timing.exit.as_mut().unwrap().remaining_quantity = -Decimal::ONE;
    assert!(matches!(
        fold.assess_outcome(timing),
        Err(Error::InvalidValidationTiming)
    ));
    timing.exit = None;
    timing.first_fill.available_at_ms = fold.window().end_exclusive_ms;
    assert_eq!(
        fold.assess_outcome(timing).unwrap(),
        FoldOutcomeDecision::ExcludedCrossesBoundary
    );
}
