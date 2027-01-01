use futures_lab::{
    Candle, CandleValues, DatasetAvailability, PositionSide, ScreenCandidateInput,
    ScreenCandidateSkip, ScreenCosts, ScreenLatency, ScreenUnknown, TrendDisposition,
    TrendExposure, create_screen_candidates,
};
use rust_decimal::Decimal;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 500_000 * HOUR;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn bar(index: u64, high: &str, low: &str, close: &str, mark: bool) -> Candle {
    let start_ms = BASE + index * HOUR;
    Candle {
        start_ms,
        effective_at_ms: start_ms + HOUR,
        available_at_ms: start_ms + HOUR + 100,
        values: CandleValues {
            open: d(close),
            high: d(high),
            low: d(low),
            close: d(close),
            volume_base: (!mark).then(|| d("1")),
            turnover_quote: (!mark).then(|| d("100")),
        },
        receipt: format!("fixture-{mark}-{index}"),
    }
}

fn costs() -> ScreenCosts {
    ScreenCosts {
        source_ref: "registered-proxy".into(),
        available_at_ms: BASE - 1,
        tick_size: d("0.01"),
        adverse_fraction: d("0.0005"),
        open_fee_rate: d("0.00055"),
        close_fee_rate: d("0.00055"),
    }
}

fn input<'a>(
    index: u64,
    contract: Option<&'a Candle>,
    mark: Option<&'a Candle>,
    costs: Option<&'a ScreenCosts>,
) -> ScreenCandidateInput<'a> {
    ScreenCandidateInput {
        expected_start_ms: BASE + index * HOUR,
        decision_at_ms: BASE + (index + 1) * HOUR + 100,
        contract,
        mark,
        costs,
        exposure: TrendExposure::Flat,
    }
}

fn warm(
    availability: DatasetAvailability,
    latency: ScreenLatency,
) -> futures_lab::ScreenCandidateSession {
    let mut session = create_screen_candidates("ETHUSDT", availability, BASE, latency).unwrap();
    for index in 0..20 {
        let c = bar(index, "101", "99", "100", false);
        let m = bar(index, "101", "99", "100", true);
        let r = session
            .observe(input(index, Some(&c), Some(&m), Some(&costs())))
            .unwrap();
        assert_eq!(
            r.skip,
            Some(ScreenCandidateSkip::Trend(TrendDisposition::Warmup))
        );
        assert!(r.candidate.is_none());
    }
    session
}

#[test]
fn freezes_candidate_only_after_known_close_without_filling_it() {
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let c = bar(20, "105", "100", "104", false);
    let m = bar(20, "105", "100", "104", true);
    let r = session
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(r.skip, None);
    assert!(!r.execution_verified);
    assert_eq!(r.trend.unwrap().candidate, Some(PositionSide::Long));
    let candidate = r.candidate.unwrap();
    assert_eq!(candidate.side, PositionSide::Long);
    assert_eq!(candidate.reference_proxy, d("104"));
    assert_eq!(candidate.average_true_range, d("2.15"));
    assert_eq!(candidate.stop, d("99.70"));
    assert_eq!(candidate.earliest_scenario_fill_ms, c.available_at_ms + 250);
    assert_eq!(candidate.entry_deadline_ms, c.effective_at_ms + 2000);
    assert_eq!(
        candidate.reference_assumption,
        "known_contract_close_reference_not_fill"
    );
}

#[test]
fn expired_latency_and_late_receipt_never_backfill() {
    for latency in [
        ScreenLatency::Ms250,
        ScreenLatency::Ms750,
        ScreenLatency::Ms2000,
    ] {
        let mut session = warm(DatasetAvailability::RestReceipt, latency);
        let mut c = bar(20, "105", "100", "104", false);
        let mut m = bar(20, "105", "100", "104", true);
        c.available_at_ms = c.effective_at_ms + 1750;
        m.available_at_ms = c.available_at_ms;
        let terms = costs();
        let mut frame = input(20, Some(&c), Some(&m), Some(&terms));
        frame.decision_at_ms = c.available_at_ms;
        let r = session.observe(frame).unwrap();
        assert_eq!(r.skip, Some(ScreenCandidateSkip::LatencyExpired));
        assert!(r.candidate.is_none());
        assert_eq!(r.availability, DatasetAvailability::RestReceipt);
        assert!(!r.execution_verified);
    }
    let mut session = warm(DatasetAvailability::RestReceipt, ScreenLatency::Ms250);
    let mut c = bar(20, "105", "100", "104", false);
    c.available_at_ms += HOUR;
    let mut frame = input(20, Some(&c), None, None);
    frame.decision_at_ms = c.available_at_ms;
    let r = session.observe(frame).unwrap();
    assert_eq!(
        r.skip,
        Some(ScreenCandidateSkip::Trend(TrendDisposition::Expired))
    );
    assert!(r.candidate.is_none());
}

#[test]
fn missing_contract_interval_is_explicit_and_resets_warmup() {
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let c = bar(20, "105", "100", "104", false);
    let m = bar(20, "105", "100", "104", true);
    let r = session
        .observe(input(20, None, Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(r.contract_unknown, Some(ScreenUnknown::MissingBar));
    assert_eq!(r.skip, Some(ScreenCandidateSkip::ContractUnknown));
    assert!(r.trend.is_none());
    assert!(
        session
            .observe(input(20, Some(&c), Some(&m), Some(&costs())))
            .is_err()
    );

    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    session
        .observe(input(20, None, Some(&m), Some(&costs())))
        .unwrap();
    let c = bar(21, "110", "100", "109", false);
    let m = bar(21, "110", "100", "109", true);
    let r = session
        .observe(input(21, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    let trend = r.trend.unwrap();
    assert_eq!(trend.disposition, TrendDisposition::Gap);
    assert_eq!(trend.missing_hours, 1);
    assert_eq!(trend.consecutive_bars, 1);
    assert!(r.candidate.is_none());
}

#[test]
fn unknown_mark_does_not_replace_it_with_contract_close() {
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let c = bar(20, "105", "100", "104", false);
    let r = session
        .observe(input(20, Some(&c), None, Some(&costs())))
        .unwrap();
    assert_eq!(r.mark_unknown, Some(ScreenUnknown::MissingBar));
    assert_eq!(r.skip, Some(ScreenCandidateSkip::MarkUnknown));
    assert_eq!(r.trend.unwrap().candidate, Some(PositionSide::Long));
    assert!(r.candidate.is_none());
    assert!(r.mark.is_none());
}

#[test]
fn future_mark_and_costs_do_not_leak_into_prefix() {
    let c = bar(20, "105", "100", "104", false);
    let mut m = bar(20, "105", "100", "104", true);
    m.available_at_ms += 1;
    let mut a = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let first = serde_json::to_vec(
        &a.observe(input(20, Some(&c), Some(&m), Some(&costs())))
            .unwrap(),
    )
    .unwrap();
    m.values.close = d("999");
    m.receipt = "future-mutated".into();
    let mut b = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let second = serde_json::to_vec(
        &b.observe(input(20, Some(&c), Some(&m), Some(&costs())))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first, second);

    let m = bar(20, "105", "100", "104", true);
    let mut later = costs();
    later.available_at_ms = c.available_at_ms + 1;
    let mut a = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms750);
    let first = a
        .observe(input(20, Some(&c), Some(&m), Some(&later)))
        .unwrap();
    assert_eq!(first.skip, Some(ScreenCandidateSkip::MissingCosts));
    assert!(first.costs.is_none());
    later.tick_size = d("-1");
    later.source_ref = "future-mutated".into();
    let mut b = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms750);
    let second = b
        .observe(input(20, Some(&c), Some(&m), Some(&later)))
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );
}

#[test]
fn known_mark_already_crossing_stop_and_open_exposure_skip() {
    let c = bar(20, "105", "100", "104", false);
    let m = bar(20, "100", "99", "99.70", true);
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let r = session
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(r.skip, Some(ScreenCandidateSkip::StopCrossed));
    assert!(r.candidate.is_none());
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let terms = costs();
    let mut frame = input(20, Some(&c), Some(&m), Some(&terms));
    frame.exposure = TrendExposure::Position;
    let r = session.observe(frame).unwrap();
    assert_eq!(
        r.skip,
        Some(ScreenCandidateSkip::Trend(
            TrendDisposition::ExposureBlocked
        ))
    );
    assert!(r.candidate.is_none());
}

#[test]
fn short_reference_and_rounding_are_frozen() {
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms750);
    let c = bar(20, "95", "94", "94", false);
    let m = bar(20, "95", "94", "94", true);
    let mut terms = costs();
    terms.tick_size = d("0.3");
    let r = session
        .observe(input(20, Some(&c), Some(&m), Some(&terms)))
        .unwrap();
    let candidate = r.candidate.unwrap();
    assert_eq!(candidate.side, PositionSide::Short);
    assert_eq!(candidate.stop, d("98.4"));
    assert_eq!(candidate.earliest_scenario_fill_ms, c.available_at_ms + 750);
}

#[test]
fn frame_order_and_known_wrong_basis_are_rejected() {
    let mut session = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
    )
    .unwrap();
    assert!(session.observe(input(1, None, None, None)).is_err());
    let mut session = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
    )
    .unwrap();
    let c = bar(0, "101", "99", "100", false);
    assert!(session.observe(input(0, Some(&c), Some(&c), None)).is_err());
    let mut session = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
    )
    .unwrap();
    let mut frame = input(0, Some(&c), None, None);
    frame.decision_at_ms = c.effective_at_ms - 1;
    assert!(session.observe(frame).is_err());
}

#[test]
fn unavailable_contract_is_not_used_even_if_mark_is_known() {
    let mut c = bar(20, "105", "100", "104", false);
    let m = bar(20, "105", "100", "104", true);
    c.available_at_ms += 1;
    let mut a = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let r = a
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(r.skip, Some(ScreenCandidateSkip::ContractUnknown));
    assert_eq!(r.contract_unknown, Some(ScreenUnknown::BarUnavailable));
    assert!(r.trend.is_none());
    assert!(r.contract.is_none());
    c.values.close = d("999");
    c.receipt = "future-contract-mutated".into();
    let mut b = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let changed = b
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&r).unwrap(),
        serde_json::to_vec(&changed).unwrap()
    );
}

#[test]
fn late_suffix_cannot_change_previous_decisions() {
    let c = bar(20, "105", "100", "104", false);
    let m = bar(20, "105", "100", "104", true);
    let mut a = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let mut b = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms250);
    let first = a
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    let second = b
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    let positive = bar(21, "110", "105", "109", false);
    let negative = bar(21, "95", "90", "91", false);
    assert_ne!(
        a.observe(input(21, Some(&positive), None, Some(&costs())))
            .unwrap(),
        b.observe(input(21, Some(&negative), None, Some(&costs())))
            .unwrap(),
    );
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );
    assert_eq!(first.candidate.unwrap().stop, d("99.7"));
}

#[test]
fn exactly_one_millisecond_before_expiry_is_still_only_a_plan() {
    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms750);
    let mut c = bar(20, "105", "100", "104", false);
    let mut m = bar(20, "105", "100", "104", true);
    c.available_at_ms = c.effective_at_ms + 1249;
    m.available_at_ms = c.available_at_ms;
    let terms = costs();
    let mut frame = input(20, Some(&c), Some(&m), Some(&terms));
    frame.decision_at_ms = c.available_at_ms;
    let report = session.observe(frame).unwrap();
    assert!(!report.execution_verified);
    assert_eq!(
        report.candidate.unwrap().earliest_scenario_fill_ms,
        c.effective_at_ms + 1999
    );

    let mut session = warm(DatasetAvailability::SyntheticFixture, ScreenLatency::Ms750);
    frame.decision_at_ms += 1;
    let report = session.observe(frame).unwrap();
    assert_eq!(report.skip, Some(ScreenCandidateSkip::LatencyExpired));
    assert!(report.candidate.is_none());
}

#[test]
fn invalid_stop_and_fail_closed_session_are_not_reinterpreted_as_fills() {
    let mut session = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
    )
    .unwrap();
    for index in 0..20 {
        let c = bar(index, "120", "1", "2", false);
        session.observe(input(index, Some(&c), None, None)).unwrap();
    }
    let c = bar(20, "121", "120", "121", false);
    let m = bar(20, "121", "120", "121", true);
    let report = session
        .observe(input(20, Some(&c), Some(&m), Some(&costs())))
        .unwrap();
    assert_eq!(report.skip, Some(ScreenCandidateSkip::InvalidStop));
    assert!(report.candidate.is_none());
    assert!(
        session
            .observe(input(20, Some(&c), Some(&m), Some(&costs())))
            .is_err()
    );
    assert!(session.observe(input(21, None, None, None)).is_err());
}
