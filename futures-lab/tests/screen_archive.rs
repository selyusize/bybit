use futures_lab::{
    Candle, CandleInterval, CandleValues, DatasetAvailability, DatasetClass, DatasetPartition,
    DatasetRecord, DatasetRecordKind, DatasetSpec, PositionSide, ProtectionEvent,
    ProtectionObservation, ScreenArchiveClock, ScreenArchiveInput, ScreenArchiveRequest,
    ScreenArchiveSession, ScreenArchiveUnknown, ScreenCandidateInput, ScreenCandidateSkip,
    ScreenCosts, ScreenLatency, TrendDisposition, TrendExposure, VerifiedDataset,
    create_protection, create_screen_archive_candidates, create_screen_candidates, read_dataset,
    seal_dataset,
};
use rust_decimal::Decimal;
use serde_json::json;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 1_734_307_200_000;
const SIGNAL: u64 = BASE + 21 * HOUR;
const SNAPSHOT: u64 = BASE + 30 * HOUR;
const RUN: u64 = SNAPSHOT + 100;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn clock() -> ScreenArchiveClock {
    ScreenArchiveClock {
        scenario_id: "offline-clock-100-150-150".into(),
        registered_at_ms: RUN - 1,
        archive_as_of_ms: SNAPSHOT,
        contract_delay_ms: 100,
        mark_delay_ms: 150,
        decision_delay_ms: 150,
    }
}

fn request() -> ScreenArchiveRequest {
    ScreenArchiveRequest {
        symbol: "ETHUSDT".into(),
        start_ms: BASE,
        end_exclusive_ms: BASE + 24 * HOUR,
        latency: ScreenLatency::Ms250,
        clock: clock(),
        run_as_of_ms: RUN,
    }
}

fn spec() -> DatasetSpec {
    DatasetSpec {
        partition: DatasetPartition::Preparation,
        data_class: DatasetClass::PublicHistorical,
        availability_model: DatasetAvailability::RestReceipt,
        start_ms: BASE,
        end_exclusive_ms: BASE + 24 * HOUR,
        exclusions: vec![],
    }
}

fn record(index: u64, mark: bool, high: &str, low: &str, close: &str) -> DatasetRecord {
    let start_ms = BASE + index * HOUR;
    let payload = if mark {
        json!({"open":close,"high":high,"low":low,"close":close})
    } else {
        json!({"open":close,"high":high,"low":low,"close":close,"volume_base":"1","turnover_quote":"100"})
    };
    DatasetRecord {
        source_ref: format!("fixture:row-{index}-{mark}"),
        source_sha256: if mark { "b".repeat(64) } else { "a".repeat(64) },
        sequence: index + 1,
        symbol: "ETHUSDT".into(),
        kind: if mark {
            DatasetRecordKind::MarkCandle
        } else {
            DatasetRecordKind::ContractCandle
        },
        start_ms,
        effective_at_ms: start_ms + HOUR,
        available_at_ms: SNAPSHOT - 1,
        payload,
    }
}

fn rows() -> Vec<DatasetRecord> {
    (0..24)
        .flat_map(|i| {
            let (h, l, c) = if i == 20 {
                ("105", "100", "104")
            } else {
                ("101", "99", "100")
            };
            [record(i, false, h, l, c), record(i, true, h, l, c)]
        })
        .collect()
}

fn verified(spec: DatasetSpec, rows: Vec<DatasetRecord>) -> VerifiedDataset {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(spec.partition.path_name())).unwrap();
    let pin = seal_dataset(dir.path(), spec, rows.into_iter().map(Ok)).unwrap();
    read_dataset(dir.path(), &pin).unwrap()
}

fn costs() -> ScreenCosts {
    ScreenCosts {
        source_ref: "historically-effective-or-registered-costs".into(),
        available_at_ms: BASE - 1,
        tick_size: d("0.01"),
        adverse_fraction: d("0.0005"),
        open_fee_rate: d("0.00055"),
        close_fee_rate: d("0.00055"),
    }
}

fn frame(index: u64, costs: Option<&ScreenCosts>) -> ScreenArchiveInput<'_> {
    ScreenArchiveInput {
        expected_start_ms: BASE + index * HOUR,
        costs,
        exposure: TrendExposure::Flat,
    }
}

fn warm<'a>(
    dataset: &'a VerifiedDataset,
    request: ScreenArchiveRequest,
) -> ScreenArchiveSession<'a> {
    let mut session = create_screen_archive_candidates(dataset, request).unwrap();
    for index in 0..20 {
        let row = session.observe(frame(index, Some(&costs()))).unwrap();
        assert_eq!(
            row.row.skip,
            Some(ScreenCandidateSkip::Trend(TrendDisposition::Warmup))
        );
    }
    session
}

#[test]
fn archive_projection_retains_actual_receipt_and_distinguishes_model_time() {
    let dataset = verified(spec(), rows());
    let mut session = warm(&dataset, request());
    assert_eq!(session.header().dataset, *dataset.reference());
    assert_eq!(
        session.header().source_availability,
        DatasetAvailability::RestReceipt
    );
    assert!(!session.header().confirmation_eligible);
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    let contract = r.contract_source.unwrap();
    let mark = r.mark_source.unwrap();
    assert_eq!(contract.record.available_at_ms, SNAPSHOT - 1);
    assert_eq!(contract.record, record(20, false, "105", "100", "104"));
    assert_eq!(contract.modeled_available_at_ms, SIGNAL + 100);
    assert_eq!(mark.record.available_at_ms, SNAPSHOT - 1);
    assert_eq!(mark.modeled_available_at_ms, SIGNAL + 150);
    assert_eq!(r.row.decision_at_ms, SIGNAL + 150);
    assert_eq!(r.row.model_version, "F1-screen-candidate-assumed-v1");
    assert_eq!(r.row.availability, DatasetAvailability::RestReceipt);
    assert_eq!(
        r.row.trend.as_ref().unwrap().model_version,
        "F1-001-trend-screen-assumed-v1"
    );
    let candidate = r.row.candidate.unwrap();
    assert_eq!(candidate.side, PositionSide::Long);
    assert_eq!(candidate.average_true_range, d("2.15"));
    assert_eq!(candidate.signal_available_ms, SIGNAL + 100);
    assert_eq!(candidate.earliest_scenario_fill_ms, SIGNAL + 400);
    assert!(!r.confirmation_eligible);
    assert!(!r.row.execution_verified);
    assert_eq!(
        dataset.records()[40],
        record(20, false, "105", "100", "104")
    );
}

#[test]
fn projected_trend_is_rejected_by_existing_protection_gate() {
    let dataset = verified(spec(), rows());
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    let trend = r.row.trend.as_ref().unwrap();
    let mut protection = create_protection(
        "ETHUSDT",
        DatasetAvailability::RestReceipt,
        d("0.01"),
        2_000,
    )
    .unwrap();
    assert!(
        protection
            .apply(ProtectionEvent::Observe(ProtectionObservation {
                now_ms: trend.decision_at_ms,
                bar: Some(trend),
                best_ask: None,
                best_bid: None,
                mark: None,
                possible_liquidation: false,
                emergency_reduction: false,
            }))
            .is_err()
    );
}

#[test]
fn actual_rest_mode_does_not_inherit_the_assumed_clock() {
    let mut actual = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::RestReceipt,
        BASE,
        ScreenLatency::Ms250,
    )
    .unwrap();
    for index in 0..21 {
        let row = record(index, false, "101", "99", "100");
        let c = Candle {
            start_ms: row.start_ms,
            effective_at_ms: row.effective_at_ms,
            available_at_ms: row.available_at_ms,
            values: CandleValues {
                open: d("100"),
                high: d("101"),
                low: d("99"),
                close: d("100"),
                volume_base: Some(d("1")),
                turnover_quote: Some(d("100")),
            },
            receipt: row.source_ref,
        };
        let report = actual
            .observe(ScreenCandidateInput {
                expected_start_ms: c.start_ms,
                decision_at_ms: c.effective_at_ms + 150,
                contract: Some(&c),
                mark: None,
                costs: Some(&costs()),
                exposure: TrendExposure::Flat,
            })
            .unwrap();
        assert_eq!(report.skip, Some(ScreenCandidateSkip::ContractUnknown));
        assert!(report.candidate.is_none());
        assert_eq!(report.model_version, "F1-screen-candidate-v1");
    }
}

#[test]
fn future_archive_receipt_is_not_projected_and_gap_resets_warmup() {
    let mut input = rows();
    input[40].available_at_ms = SNAPSHOT + 1;
    input[40].payload = json!({"not":"a candle"});
    let dataset = verified(spec(), input);
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(
        r.contract_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    assert!(r.contract_source.is_none());
    assert!(r.row.trend.is_none());
    assert!(r.row.candidate.is_none());
    let next = session.observe(frame(21, Some(&costs()))).unwrap();
    assert_eq!(next.row.trend.unwrap().disposition, TrendDisposition::Gap);
}

#[test]
fn delayed_model_mark_and_actual_terms_remain_unknown() {
    let dataset = verified(spec(), rows());
    let mut config = request();
    config.clock.mark_delay_ms = 151;
    let mut session = warm(&dataset, config);
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(
        r.mark_unknown,
        Some(ScreenArchiveUnknown::ModeledUnavailable)
    );
    assert!(r.mark_source.is_none());
    assert_eq!(r.row.skip, Some(ScreenCandidateSkip::MarkUnknown));

    let mut session = warm(&dataset, request());
    let mut terms = costs();
    terms.available_at_ms = SNAPSHOT - 1;
    let r = session.observe(frame(20, Some(&terms))).unwrap();
    assert_eq!(r.row.skip, Some(ScreenCandidateSkip::MissingCosts));
    assert!(r.row.costs.is_none());
}

#[test]
fn modeled_delay_at_expiry_still_blocks_entry() {
    let dataset = verified(spec(), rows());
    let mut config = request();
    config.clock.decision_delay_ms = 1750;
    let mut session = warm(&dataset, config);
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(r.row.skip, Some(ScreenCandidateSkip::LatencyExpired));
    assert!(r.row.candidate.is_none());
}

#[test]
fn changing_suffix_and_out_of_snapshot_payload_does_not_change_prefix_rows() {
    let original = rows();
    let mut changed = original.clone();
    changed[42].payload = json!({"open":"99","high":"100","low":"98","close":"99","volume_base":"1","turnover_quote":"100"});
    changed[42].source_sha256 = "c".repeat(64);
    let a = verified(spec(), original);
    let b = verified(spec(), changed);
    assert_ne!(a.reference(), b.reference());
    let mut a = warm(&a, request());
    let mut b = warm(&b, request());
    let left = a.observe(frame(20, Some(&costs()))).unwrap();
    let right = b.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(
        serde_json::to_vec(&left).unwrap(),
        serde_json::to_vec(&right).unwrap()
    );
    assert_ne!(
        a.observe(frame(21, Some(&costs()))).unwrap(),
        b.observe(frame(21, Some(&costs()))).unwrap()
    );

    let mut first = rows();
    first[40].available_at_ms = SNAPSHOT + 1;
    let mut second = first.clone();
    second[40].payload = json!({"bad":"future"});
    second[40].source_sha256 = "c".repeat(64);
    let a = verified(spec(), first);
    let b = verified(spec(), second);
    let mut a = warm(&a, request());
    let mut b = warm(&b, request());
    assert_eq!(
        a.observe(frame(20, Some(&costs()))).unwrap(),
        b.observe(frame(20, Some(&costs()))).unwrap()
    );
}

#[test]
fn equivalent_duplicates_have_stable_selection_and_conflicting_duplicates_halt() {
    let mut input = rows();
    let mut duplicate = record(20, false, "105", "100", "104");
    duplicate.source_ref = "duplicate:earlier".into();
    duplicate.available_at_ms = SNAPSHOT - 2;
    input.push(duplicate.clone());
    let dataset = verified(spec(), input.clone());
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    let source = r.contract_source.unwrap();
    assert_eq!(source.record, duplicate);
    assert_eq!(source.equivalent_records, 2);
    input.reverse();
    let reversed = verified(spec(), input.clone());
    let mut other = warm(&reversed, request());
    assert_eq!(
        other
            .observe(frame(20, Some(&costs())))
            .unwrap()
            .contract_source
            .unwrap(),
        source
    );

    input[0].payload = json!({"open":"103","high":"105","low":"100","close":"103","volume_base":"1","turnover_quote":"100"});
    let conflicted = verified(spec(), input);
    let mut session = warm(&conflicted, request());
    assert!(session.observe(frame(20, Some(&costs()))).is_err());
    assert!(session.observe(frame(21, Some(&costs()))).is_err());
}

#[test]
fn excluded_intervals_remain_unknown_and_wrong_hour_rows_are_rejected() {
    let mut s = spec();
    s.exclusions.push(futures_lab::DatasetRange {
        start_ms: BASE + 20 * HOUR,
        end_exclusive_ms: SIGNAL,
    });
    let dataset = verified(
        s,
        rows()
            .into_iter()
            .filter(|r| r.start_ms != BASE + 20 * HOUR)
            .collect(),
    );
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(r.contract_unknown, Some(ScreenArchiveUnknown::Excluded));
    assert_eq!(r.mark_unknown, Some(ScreenArchiveUnknown::Excluded));
    assert!(r.row.candidate.is_none());
    assert!(session.observe(frame(22, Some(&costs()))).is_err());
}

#[test]
fn registration_and_source_scope_are_fail_closed() {
    let dataset = verified(spec(), rows());
    let mut config = request();
    config.clock.registered_at_ms = RUN + 1;
    assert!(create_screen_archive_candidates(&dataset, config).is_err());
    let mut config = request();
    config.clock.archive_as_of_ms = RUN + 1;
    assert!(create_screen_archive_candidates(&dataset, config).is_err());
    let mut config = request();
    config.end_exclusive_ms += HOUR;
    assert!(create_screen_archive_candidates(&dataset, config).is_err());
    let mut config = request();
    config.clock.contract_delay_ms = HOUR + 1;
    assert!(create_screen_archive_candidates(&dataset, config).is_err());

    let mut captured = spec();
    captured.availability_model = DatasetAvailability::CapturedArrival;
    let captured = verified(captured, rows());
    assert!(create_screen_archive_candidates(&captured, request()).is_err());
    let mut fixture = spec();
    fixture.data_class = DatasetClass::Fixture;
    fixture.availability_model = DatasetAvailability::SyntheticFixture;
    let fixture = verified(fixture, rows());
    assert!(create_screen_archive_candidates(&fixture, request()).is_err());
    let (begin, _) = DatasetPartition::SealedControl.bounds();
    let mut control = spec();
    control.partition = DatasetPartition::SealedControl;
    control.start_ms = begin;
    control.end_exclusive_ms = begin + HOUR;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(control.partition.path_name())).unwrap();
    let mut row = record(0, false, "101", "99", "100");
    row.start_ms = begin;
    row.effective_at_ms = begin + HOUR;
    row.available_at_ms = begin + HOUR + 1;
    let pin = seal_dataset(dir.path(), control, [Ok(row)]).unwrap();
    assert!(matches!(
        read_dataset(dir.path(), &pin),
        Err(futures_lab::Error::DatasetSealed)
    ));
}

#[test]
fn minute_records_are_not_promoted_to_hourly_close() {
    let mut input = rows();
    input[40].effective_at_ms = input[40].start_ms + CandleInterval::Minute.milliseconds();
    let dataset = verified(spec(), input);
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(
        r.contract_unknown,
        Some(ScreenArchiveUnknown::MissingFromSnapshot)
    );
    assert!(r.row.candidate.is_none());
}

fn archived_entry_scenario() -> futures_lab::ScreenEntryScenario {
    futures_lab::ScreenEntryScenario {
        source_ref: "offline-reference-price".into(),
        registered_at_ms: RUN - 1,
        price_model: futures_lab::ScreenEntryPriceModel::ReferenceProxy,
    }
}

#[test]
fn archived_clock_connects_to_conditional_delayed_entry_without_rewriting_receipts() {
    use futures_lab::{ScreenEntryOutcome, ScreenEntryReason, create_screen_archive_entries};
    let dataset = verified(spec(), rows());
    let scenario = archived_entry_scenario();
    let mut session = create_screen_archive_entries(&dataset, request(), scenario.clone()).unwrap();
    assert_eq!(session.header().entry_scenario, Some(scenario));
    assert!(!session.header().confirmation_eligible);
    for index in 0..20 {
        assert!(
            session
                .observe(frame(index, Some(&costs())))
                .unwrap()
                .row
                .candidate
                .is_none()
        );
    }
    let mut row = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(
        row.row.candidate.as_ref().unwrap().reference_proxy,
        d("104")
    );
    row.row.candidate.as_mut().unwrap().reference_proxy = d("999");
    let pending = session.resolve(SIGNAL + 399).unwrap();
    assert_eq!(pending.entry.outcome, ScreenEntryOutcome::Pending);
    assert_eq!(pending.entry.reason, Some(ScreenEntryReason::AwaitingTime));
    let report = session.resolve(SIGNAL + 400).unwrap();
    assert!(!report.confirmation_eligible);
    assert_eq!(
        report.entry.model_version,
        "F1-screen-entry-proxy-assumed-v1"
    );
    assert_eq!(
        report
            .archive_candidate
            .contract_source
            .unwrap()
            .record
            .available_at_ms,
        SNAPSHOT - 1
    );
    assert_eq!(report.entry.outcome, ScreenEntryOutcome::Conditional);
    assert!(!report.entry.execution_verified);
    assert!(!report.entry.risk_verified);
    let entry = report.entry.entry.unwrap();
    assert_eq!(entry.price_proxy, d("104.06"));
    assert_eq!(entry.modeled_effective_ms, SIGNAL + 400);
    assert_eq!(entry.stop, d("99.70"));
    assert!(session.resolve(SIGNAL + 401).is_err());
}

#[test]
fn archive_entry_disallows_timed_point_model_and_late_registration() {
    use futures_lab::{ScreenEntryPriceModel, create_screen_archive_entries};
    let dataset = verified(spec(), rows());
    let mut scenario = archived_entry_scenario();
    scenario.price_model = ScreenEntryPriceModel::TimedContractProxy;
    assert!(create_screen_archive_entries(&dataset, request(), scenario).is_err());
    let mut scenario = archived_entry_scenario();
    scenario.registered_at_ms = RUN + 1;
    assert!(create_screen_archive_entries(&dataset, request(), scenario).is_err());
    let mut session =
        create_screen_archive_entries(&dataset, request(), archived_entry_scenario()).unwrap();
    for index in 0..21 {
        session.observe(frame(index, Some(&costs()))).unwrap();
    }
    assert!(session.observe(frame(21, Some(&costs()))).is_err());
}

#[test]
fn hidden_known_archive_body_is_not_decoded_before_assumed_availability() {
    let mut input = rows();
    input[40].payload = json!({"bad":"not visible to model"});
    let dataset = verified(spec(), input);
    let mut config = request();
    config.clock.contract_delay_ms = 151;
    let mut session = create_screen_archive_candidates(&dataset, config).unwrap();
    for index in 0..21 {
        let r = session.observe(frame(index, Some(&costs()))).unwrap();
        assert_eq!(
            r.contract_unknown,
            Some(ScreenArchiveUnknown::ModeledUnavailable)
        );
        assert!(r.contract_source.is_none());
        assert!(r.row.candidate.is_none());
    }
}

#[test]
fn archive_cutoff_is_inclusive_and_known_invalid_payload_fails_closed() {
    let mut input = rows();
    input[40].available_at_ms = SNAPSHOT;
    let dataset = verified(spec(), input.clone());
    let mut session = warm(&dataset, request());
    let r = session.observe(frame(20, Some(&costs()))).unwrap();
    assert_eq!(r.contract_source.unwrap().record.available_at_ms, SNAPSHOT);
    assert!(r.row.candidate.is_some());
    input[40].payload = json!({"open":"104","high":"103","low":"100","close":"104","volume_base":"1","turnover_quote":"100"});
    let dataset = verified(spec(), input);
    let mut session = warm(&dataset, request());
    assert!(session.observe(frame(20, Some(&costs()))).is_err());
    assert!(session.observe(frame(21, Some(&costs()))).is_err());
}

#[test]
fn historical_decision_cannot_advance_past_declared_run_as_of() {
    let dataset = verified(spec(), rows());
    let mut config = request();
    config.run_as_of_ms = config.end_exclusive_ms + 149;
    config.clock.archive_as_of_ms = config.end_exclusive_ms;
    config.clock.registered_at_ms = config.end_exclusive_ms;
    assert!(create_screen_archive_candidates(&dataset, config).is_err());
}

#[test]
fn archived_entry_expiry_preserves_unknown_result_and_original_source() {
    use futures_lab::{ScreenEntryOutcome, ScreenEntryReason, create_screen_archive_entries};
    let dataset = verified(spec(), rows());
    let mut session =
        create_screen_archive_entries(&dataset, request(), archived_entry_scenario()).unwrap();
    for index in 0..21 {
        session.observe(frame(index, Some(&costs()))).unwrap();
    }
    let report = session.resolve(SIGNAL + 2000).unwrap();
    assert_eq!(report.entry.outcome, ScreenEntryOutcome::Unknown);
    assert_eq!(
        report.entry.reason,
        Some(ScreenEntryReason::DeadlineExpired)
    );
    assert!(report.entry.entry.is_none());
    assert_eq!(
        report
            .archive_candidate
            .mark_source
            .unwrap()
            .record
            .available_at_ms,
        SNAPSHOT - 1
    );
    let r = session
        .observe(ScreenArchiveInput {
            expected_start_ms: SIGNAL,
            costs: Some(&costs()),
            exposure: TrendExposure::Unknown,
        })
        .unwrap();
    assert!(r.row.candidate.is_none());
}

#[test]
fn archived_entry_resolution_cannot_go_beyond_run_as_of() {
    let dataset = verified(spec(), rows());
    let mut session =
        futures_lab::create_screen_archive_entries(&dataset, request(), archived_entry_scenario())
            .unwrap();
    for index in 0..21 {
        session.observe(frame(index, Some(&costs()))).unwrap();
    }
    assert!(session.resolve(RUN + 1).is_err());
    assert!(session.resolve(SIGNAL + 400).is_err());
}
