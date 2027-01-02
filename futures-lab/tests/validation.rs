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

fn warmup_request(start: u64) -> futures_lab::FoldWarmupRequest {
    futures_lab::FoldWarmupRequest {
        symbol: "ETHUSDT".into(),
        hours: 21,
        clock: futures_lab::ScreenArchiveClock {
            scenario_id: "fixture:warmup".into(),
            registered_at_ms: start - 22 * HOUR,
            archive_as_of_ms: start + HOUR,
            contract_delay_ms: 100,
            mark_delay_ms: 0,
            decision_delay_ms: 100,
        },
        run_as_of_ms: start + HOUR,
    }
}

fn warmup_record(
    start: u64,
    sequence: u64,
    kind: DatasetRecordKind,
    received: u64,
) -> DatasetRecord {
    let payload = if kind == DatasetRecordKind::ContractCandle {
        json!({"open":"100","high":"101","low":"99","close":"100","volume_base":"5","turnover_quote":"500","unrelated":"not projected"})
    } else {
        json!({"open":"100","high":"101","low":"99","close":"100"})
    };
    DatasetRecord {
        source_ref: "fixture:warmup".into(),
        source_sha256: "b".repeat(64),
        sequence,
        symbol: "ETHUSDT".into(),
        kind,
        start_ms: start,
        effective_at_ms: start + HOUR,
        available_at_ms: received,
        payload,
    }
}

#[test]
fn warmup_scope_rejects_non_predecessors_before_io() {
    use futures_lab::read_selection_warmup;
    let root = tempfile::tempdir().unwrap();
    let fold = SelectionFold::new(DatasetPartition::Validation2).unwrap();
    let request = warmup_request(fold.window().start_ms);
    for partition in [DatasetPartition::Preparation, DatasetPartition::Validation2] {
        let pin = DatasetRef {
            partition,
            manifest_sha256: "a".repeat(64),
        };
        assert!(matches!(
            read_selection_warmup(root.path(), &fold, &pin, &request),
            Err(Error::ValidationFoldMismatch)
        ));
    }
    let pin = DatasetRef {
        partition: DatasetPartition::SealedControl,
        manifest_sha256: "a".repeat(64),
    };
    assert!(matches!(
        read_selection_warmup(root.path(), &fold, &pin, &request),
        Err(Error::DatasetSealed)
    ));
    let prep = SelectionFold::new(DatasetPartition::Preparation).unwrap();
    let pin = DatasetRef {
        partition: DatasetPartition::Preparation,
        manifest_sha256: "a".repeat(64),
    };
    assert!(matches!(
        read_selection_warmup(
            root.path(),
            &prep,
            &pin,
            &warmup_request(prep.window().start_ms)
        ),
        Err(Error::ValidationFoldMismatch)
    ));
}

#[test]
fn warmup_projects_only_causal_preceding_bars_with_receipt_evidence() {
    use futures_lab::{ScreenArchiveUnknown, read_selection_warmup};
    let root = tempfile::tempdir().unwrap();
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let start = fold.window().start_ms;
    let partition = DatasetPartition::Preparation;
    std::fs::create_dir(root.path().join(partition.path_name())).unwrap();
    let mut records = Vec::new();
    let received = start + 500;
    for i in 1..=22 {
        let bar = start - i * HOUR;
        if i != 3 {
            records.push(warmup_record(
                bar,
                i * 3,
                DatasetRecordKind::ContractCandle,
                if i == 4 { start + HOUR + 1 } else { received },
            ));
        }
        records.push(warmup_record(
            bar,
            i * 3 + 1,
            DatasetRecordKind::MarkCandle,
            received,
        ));
    }
    records.push(warmup_record(
        start - 2 * HOUR,
        100,
        DatasetRecordKind::ContractCandle,
        received,
    ));
    let pin = seal_dataset(
        root.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: start - 22 * HOUR,
            end_exclusive_ms: start,
            exclusions: vec![],
        },
        records.into_iter().map(Ok),
    )
    .unwrap();
    let request = warmup_request(start);
    let warmup = read_selection_warmup(root.path(), &fold, &pin, &request).unwrap();
    assert_eq!(warmup.dataset, pin);
    assert_eq!(warmup.bars.len(), 21);
    assert_eq!(warmup.bars[0].start_ms, start - 21 * HOUR);
    assert_eq!(warmup.bars[20].end_exclusive_ms, start);
    assert_eq!(
        warmup.bars[20].contract_unknown,
        Some(ScreenArchiveUnknown::ModeledUnavailable)
    );
    assert!(warmup.bars[20].contract.is_none());
    assert_eq!(
        warmup.bars[20]
            .mark
            .as_ref()
            .unwrap()
            .candle
            .available_at_ms,
        start
    );
    let prior = warmup.bars[19].contract.as_ref().unwrap();
    assert_eq!(prior.candle.available_at_ms, start - HOUR + 100);
    assert_eq!(prior.original_available_at_ms, received);
    assert_eq!(prior.equivalent_records, 2);
    assert_eq!(
        warmup.bars[18].contract_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    assert_eq!(
        warmup.bars[17].contract_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    assert!(!warmup.confirmation_eligible);
    let value = serde_json::to_string(&warmup).unwrap();
    assert!(!value.contains("unrelated"));
    assert!(!value.contains("candidate"));
    let mut invalid = request;
    invalid.hours = 20;
    assert!(read_selection_warmup(root.path(), &fold, &pin, &invalid).is_err());
}

#[test]
fn warmup_preserves_exclusions_and_missing_coverage() {
    use futures_lab::{DatasetRange, ScreenArchiveUnknown, read_selection_warmup};
    let root = tempfile::tempdir().unwrap();
    let fold = SelectionFold::new(DatasetPartition::Validation2).unwrap();
    let start = fold.window().start_ms;
    let partition = DatasetPartition::Validation1;
    std::fs::create_dir(root.path().join(partition.path_name())).unwrap();
    let pin = seal_dataset(
        root.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: start - 4 * HOUR,
            end_exclusive_ms: start,
            exclusions: vec![DatasetRange {
                start_ms: start - 3 * HOUR,
                end_exclusive_ms: start - 2 * HOUR,
            }],
        },
        [Ok(warmup_record(
            start - 2 * HOUR,
            1,
            DatasetRecordKind::ContractCandle,
            start,
        ))],
    )
    .unwrap();
    let mut request = warmup_request(start);
    request.clock.contract_delay_ms = 0;
    request.clock.decision_delay_ms = 0;
    let result = read_selection_warmup(root.path(), &fold, &pin, &request).unwrap();
    assert_eq!(
        result.bars[0].contract_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    assert_eq!(
        result.bars[18].contract_unknown,
        Some(ScreenArchiveUnknown::Excluded)
    );
    assert_eq!(
        result.bars[18].mark_unknown,
        Some(ScreenArchiveUnknown::Excluded)
    );
    assert!(result.bars[19].contract.is_some());
    assert_eq!(
        result.bars[19].mark_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    request.hours = 742;
    assert!(read_selection_warmup(root.path(), &fold, &pin, &request).is_err());
    request.hours = 21;
    let mut wrong_pin = pin;
    wrong_pin.manifest_sha256 = "c".repeat(64);
    assert!(read_selection_warmup(root.path(), &fold, &wrong_pin, &request).is_err());
}

#[test]
fn warmup_rejects_conflicting_causal_bars_but_not_unavailable_payload() {
    use futures_lab::read_selection_warmup;
    let root = tempfile::tempdir().unwrap();
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let start = fold.window().start_ms;
    let partition = DatasetPartition::Preparation;
    std::fs::create_dir(root.path().join(partition.path_name())).unwrap();
    let a = warmup_record(
        start - 2 * HOUR,
        1,
        DatasetRecordKind::ContractCandle,
        start,
    );
    let mut b = a.clone();
    b.sequence = 2;
    b.payload["close"] = json!("99");
    let mut late = warmup_record(start - HOUR, 3, DatasetRecordKind::ContractCandle, start);
    late.payload = json!({"bad":"not a candle"});
    let spec = DatasetSpec {
        partition,
        data_class: DatasetClass::PublicHistorical,
        availability_model: DatasetAvailability::RestReceipt,
        start_ms: start - 21 * HOUR,
        end_exclusive_ms: start,
        exclusions: vec![],
    };
    let pin = seal_dataset(
        root.path(),
        spec.clone(),
        [Ok(a.clone()), Ok(b), Ok(late.clone())],
    )
    .unwrap();
    let request = warmup_request(start);
    assert!(matches!(
        read_selection_warmup(root.path(), &fold, &pin, &request),
        Err(Error::InvalidScreen)
    ));
    let pin = seal_dataset(root.path(), spec, [Ok(a), Ok(late)]).unwrap();
    let result = read_selection_warmup(root.path(), &fold, &pin, &request).unwrap();
    assert!(result.bars[20].contract.is_none());
    assert!(result.bars[19].contract.is_some());
}

fn fold_request(fold: &SelectionFold) -> futures_lab::ScreenArchiveRequest {
    let w = fold.window();
    let mut clock = warmup_request(w.start_ms).clock;
    clock.archive_as_of_ms = w.end_exclusive_ms + HOUR;
    clock.contract_delay_ms = 0;
    clock.mark_delay_ms = 0;
    clock.decision_delay_ms = 0;
    futures_lab::ScreenArchiveRequest {
        symbol: "ETHUSDT".into(),
        start_ms: w.start_ms,
        end_exclusive_ms: w.end_exclusive_ms,
        latency: futures_lab::ScreenLatency::Ms250,
        clock,
        run_as_of_ms: w.end_exclusive_ms + HOUR,
    }
}

fn fold_dataset(
    partition: DatasetPartition,
    rows: Vec<DatasetRecord>,
) -> futures_lab::VerifiedDataset {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(partition.path_name())).unwrap();
    let (start_ms, end_exclusive_ms) = partition.bounds();
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms,
            end_exclusive_ms,
            exclusions: vec![],
        },
        rows.into_iter().map(Ok),
    )
    .unwrap();
    futures_lab::read_dataset(dir.path(), &pin).unwrap()
}

fn fold_costs(start: u64) -> futures_lab::ScreenCosts {
    futures_lab::ScreenCosts {
        source_ref: "fixture:fold-costs".into(),
        available_at_ms: start - 1,
        tick_size: "0.01".parse().unwrap(),
        adverse_fraction: "0.0005".parse().unwrap(),
        open_fee_rate: "0.00055".parse().unwrap(),
        close_fee_rate: "0.00055".parse().unwrap(),
    }
}

fn breakout_rows(start: u64, index: u64, received: u64, close: &str) -> Vec<DatasetRecord> {
    let mut c = warmup_record(
        start,
        index * 2 + 1,
        DatasetRecordKind::ContractCandle,
        received,
    );
    let mut m = warmup_record(
        start,
        index * 2 + 2,
        DatasetRecordKind::MarkCandle,
        received,
    );
    for r in [&mut c, &mut m] {
        r.payload["open"] = json!(close);
        r.payload["high"] = json!(close);
        r.payload["close"] = json!(close);
    }
    vec![c, m]
}

#[test]
fn fold_candidates_seed_only_indicators_and_start_on_new_hour() {
    use futures_lab::{PositionSide, TrendDisposition, create_selection_candidates};
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let start = fold.window().start_ms;
    let request = fold_request(&fold);
    let cutoff = request.clock.archive_as_of_ms;
    let prior = fold_dataset(
        DatasetPartition::Preparation,
        (0..21)
            .flat_map(|i| {
                let bar = start - (21 - i) * HOUR;
                if i == 20 {
                    breakout_rows(bar, i, cutoff, "104")
                } else {
                    vec![
                        warmup_record(bar, i * 2 + 1, DatasetRecordKind::ContractCandle, cutoff),
                        warmup_record(bar, i * 2 + 2, DatasetRecordKind::MarkCandle, cutoff),
                    ]
                }
            })
            .collect(),
    );
    let current = fold_dataset(
        DatasetPartition::Validation1,
        breakout_rows(start, 0, cutoff, "110"),
    );
    let costs = fold_costs(start);
    let mut session =
        create_selection_candidates(&fold, &current, Some((&prior, 21)), request.clone()).unwrap();
    assert_eq!(&session.header().current.dataset, current.reference());
    assert_eq!(
        &session.header().warmup.as_ref().unwrap().dataset,
        prior.reference()
    );
    assert_eq!(
        session.header().warmup.as_ref().unwrap().request.clock,
        request.clock
    );
    assert!(session.header().candidate_only);
    assert!(!session.header().confirmation_eligible);
    let report = session.observe(start, Some(&costs)).unwrap();
    assert_eq!(report.timing, FoldEntryDecision::EligibleTimingOnly);
    let row = report.archive.as_ref().unwrap();
    assert_eq!(row.row.trend.as_ref().unwrap().consecutive_bars, 22);
    assert_eq!(row.row.candidate.as_ref().unwrap().side, PositionSide::Long);
    assert_eq!(
        row.row.candidate.as_ref().unwrap().signal_effective_ms,
        start + HOUR
    );
    assert_ne!(row.model_version, "F1-screen-archive-assumed-v1");
    let mut fresh = create_selection_candidates(&fold, &current, None, request.clone()).unwrap();
    assert_eq!(
        fresh
            .observe(start, Some(&costs))
            .unwrap()
            .archive
            .unwrap()
            .row
            .trend
            .unwrap()
            .disposition,
        TrendDisposition::Warmup
    );
    let mut delayed = request;
    delayed.clock.contract_delay_ms = 100;
    delayed.clock.decision_delay_ms = 100;
    let mut gap =
        create_selection_candidates(&fold, &current, Some((&prior, 21)), delayed).unwrap();
    assert!(
        gap.header()
            .warmup
            .as_ref()
            .unwrap()
            .bars
            .last()
            .unwrap()
            .contract
            .is_none()
    );
    let row = gap
        .observe(start, Some(&costs))
        .unwrap()
        .archive
        .unwrap()
        .row;
    assert_eq!(row.trend.unwrap().disposition, TrendDisposition::Gap);
    assert!(row.candidate.is_none());
}

#[test]
fn fold_candidates_block_embargo_and_never_decode_boundary_bar() {
    use futures_lab::{TrendDisposition, create_selection_candidates};
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let w = fold.window();
    let request = fold_request(&fold);
    let cutoff = request.clock.archive_as_of_ms;
    let embargo_close = w.end_exclusive_ms - WEEK;
    let mut records: Vec<_> = (0..21)
        .flat_map(|i| {
            let bar = embargo_close - (22 - i) * HOUR;
            vec![
                warmup_record(bar, i * 2 + 1, DatasetRecordKind::ContractCandle, cutoff),
                warmup_record(bar, i * 2 + 2, DatasetRecordKind::MarkCandle, cutoff),
            ]
        })
        .collect();
    records.extend(breakout_rows(embargo_close - HOUR, 21, cutoff, "104"));
    let mut boundary = warmup_record(
        w.end_exclusive_ms - HOUR,
        99,
        DatasetRecordKind::ContractCandle,
        cutoff,
    );
    boundary.payload = json!({"invalid":"not available inside fold"});
    records.push(boundary);
    let dataset = fold_dataset(DatasetPartition::Validation1, records);
    let costs = fold_costs(w.start_ms);
    let mut session = create_selection_candidates(&fold, &dataset, None, request).unwrap();
    for start in (w.start_ms..w.end_exclusive_ms).step_by(HOUR as usize) {
        let result = session.observe(start, Some(&costs)).unwrap();
        if start + HOUR == embargo_close {
            assert_eq!(result.timing, FoldEntryDecision::Embargo);
            let row = result.archive.unwrap().row;
            assert_eq!(
                row.trend.as_ref().unwrap().disposition,
                TrendDisposition::ExposureBlocked
            );
            assert!(row.trend.as_ref().unwrap().breakout.is_some());
            assert!(row.trend.as_ref().unwrap().candidate.is_none());
            assert!(row.candidate.is_none());
        } else if start + HOUR == w.end_exclusive_ms {
            assert_eq!(result.timing, FoldEntryDecision::OutsideFold);
            assert!(result.archive.is_none());
        }
    }
    assert!(session.observe(w.end_exclusive_ms, Some(&costs)).is_err());
}

#[test]
fn fold_candidate_runner_requires_the_registered_full_window_and_latches_bad_order() {
    use futures_lab::create_selection_candidates;
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let start = fold.window().start_ms;
    let request = fold_request(&fold);
    let current = fold_dataset(
        DatasetPartition::Validation1,
        breakout_rows(start, 0, request.clock.archive_as_of_ms, "110"),
    );
    let prior_fold = SelectionFold::new(DatasetPartition::Preparation).unwrap();
    assert!(matches!(
        create_selection_candidates(&prior_fold, &current, None, fold_request(&prior_fold)),
        Err(Error::ValidationFoldMismatch)
    ));
    assert!(matches!(
        create_selection_candidates(&fold, &current, Some((&current, 21)), request.clone()),
        Err(Error::ValidationFoldMismatch)
    ));
    let mut shifted = request.clone();
    shifted.start_ms += HOUR;
    assert!(matches!(
        create_selection_candidates(&fold, &current, None, shifted),
        Err(Error::ValidationFoldMismatch)
    ));
    let mut session = create_selection_candidates(&fold, &current, None, request).unwrap();
    assert!(session.observe(start + HOUR, None).is_err());
    assert!(session.observe(start, None).is_err());
}

#[test]
fn fold_candidate_prefix_is_independent_of_future_suffix_and_expired_entries() {
    use futures_lab::create_selection_candidates;
    let fold = SelectionFold::new(DatasetPartition::Validation1).unwrap();
    let w = fold.window();
    let mut request = fold_request(&fold);
    let cutoff = request.clock.archive_as_of_ms;
    let mut first = breakout_rows(w.start_ms, 0, cutoff, "110");
    let mut second = first.clone();
    first.extend(breakout_rows(w.start_ms + HOUR, 1, cutoff, "120"));
    second.extend(breakout_rows(w.start_ms + HOUR, 1, cutoff, "105"));
    let a = fold_dataset(DatasetPartition::Validation1, first);
    let b = fold_dataset(DatasetPartition::Validation1, second);
    let mut s1 = create_selection_candidates(&fold, &a, None, request.clone()).unwrap();
    let mut s2 = create_selection_candidates(&fold, &b, None, request.clone()).unwrap();
    assert_ne!(s1.header().current.dataset, s2.header().current.dataset);
    let r1 = s1.observe(w.start_ms, None).unwrap();
    let r2 = s2.observe(w.start_ms, None).unwrap();
    assert_eq!(
        serde_json::to_vec(&r1).unwrap(),
        serde_json::to_vec(&r2).unwrap()
    );
    assert_ne!(
        serde_json::to_vec(&s1.observe(w.start_ms + HOUR, None).unwrap()).unwrap(),
        serde_json::to_vec(&s2.observe(w.start_ms + HOUR, None).unwrap()).unwrap()
    );
    request.clock.decision_delay_ms = DELAY;
    let mut expired = create_selection_candidates(&fold, &a, None, request).unwrap();
    let r = expired.observe(w.start_ms, None).unwrap();
    assert_eq!(r.timing, FoldEntryDecision::Expired);
    assert_eq!(
        r.archive.unwrap().row.exposure,
        futures_lab::TrendExposure::Unknown
    );
}
