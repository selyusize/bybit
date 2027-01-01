use futures_lab::{
    Candle, CandleKind, CandleValues, DatasetAvailability, PositionSide, ScreenCandidateInput,
    ScreenCosts, ScreenEntryInput, ScreenEntryOutcome, ScreenEntryPriceModel,
    ScreenEntryPricePoint, ScreenEntryReason, ScreenEntryScenario, ScreenEntrySession,
    ScreenLatency, TrendExposure, create_screen_entries,
};
use rust_decimal::Decimal;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 500_000 * HOUR;
const SIGNAL: u64 = BASE + 21 * HOUR;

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
        source_ref: "registered-costs".into(),
        available_at_ms: BASE - 1,
        tick_size: d("0.01"),
        adverse_fraction: d("0.0005"),
        open_fee_rate: d("0.00055"),
        close_fee_rate: d("0.00055"),
    }
}

fn scenario(model: ScreenEntryPriceModel) -> ScreenEntryScenario {
    ScreenEntryScenario {
        source_ref: "registered-entry-scenario".into(),
        registered_at_ms: BASE - 1,
        price_model: model,
    }
}

fn observe(
    session: &mut ScreenEntrySession,
    index: u64,
    contract: &Candle,
    mark: &Candle,
    costs: &ScreenCosts,
) -> futures_lab::ScreenCandidateReport {
    session
        .observe(ScreenCandidateInput {
            expected_start_ms: BASE + index * HOUR,
            decision_at_ms: contract.available_at_ms.max(mark.available_at_ms),
            contract: Some(contract),
            mark: Some(mark),
            costs: Some(costs),
            exposure: TrendExposure::Flat,
        })
        .unwrap()
}

fn warm(
    model: ScreenEntryPriceModel,
    side: PositionSide,
    costs: &ScreenCosts,
) -> ScreenEntrySession {
    let mut session = create_screen_entries(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
        scenario(model),
    )
    .unwrap();
    for index in 0..20 {
        let c = bar(index, "101", "99", "100", false);
        let m = bar(index, "101", "99", "100", true);
        assert!(
            observe(&mut session, index, &c, &m, costs)
                .candidate
                .is_none()
        );
    }
    let (h, l, close) = match side {
        PositionSide::Long => ("105", "100", "104"),
        PositionSide::Short => ("95", "94", "94"),
    };
    let c = bar(20, h, l, close, false);
    let m = bar(20, h, l, close, true);
    assert_eq!(
        observe(&mut session, 20, &c, &m, costs)
            .candidate
            .unwrap()
            .side,
        side
    );
    session
}

fn price_point(price: &str) -> ScreenEntryPricePoint {
    ScreenEntryPricePoint {
        symbol: "ETHUSDT".into(),
        kind: CandleKind::Contract,
        price: d(price),
        effective_at_ms: SIGNAL + 350,
        available_at_ms: SIGNAL + 351,
        receipt: "explicit-contract-point".into(),
    }
}

fn resolve<'a>(as_of_ms: u64, price: Option<&'a ScreenEntryPricePoint>) -> ScreenEntryInput<'a> {
    ScreenEntryInput { as_of_ms, price }
}

#[test]
fn registered_reference_proxy_is_delayed_and_conditional_not_actual_execution() {
    let mut session = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Long,
        &costs(),
    );
    let r = session.resolve(resolve(SIGNAL + 349, None)).unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Pending);
    assert_eq!(r.reason, Some(ScreenEntryReason::AwaitingTime));
    assert!(r.entry.is_none());
    let r = session.resolve(resolve(SIGNAL + 350, None)).unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Conditional);
    assert_eq!(r.reason, None);
    assert!(!r.execution_verified);
    assert!(!r.risk_verified);
    assert!(!r.funding_included);
    let e = r.entry.unwrap();
    assert_eq!(e.price_proxy, d("104.06"));
    assert_eq!(e.limit_price, d("104.20"));
    assert_eq!(e.open_fee_per_base, d("0.057233"));
    assert_eq!(e.stop, d("99.70"));
    assert_eq!(e.f2_profit, Some(d("112.78")));
    assert_eq!(e.modeled_effective_ms, SIGNAL + 350);
    assert_eq!(e.model_available_ms, SIGNAL + 350);
    assert_eq!(e.source_price, d("104"));
    assert!(e.point.is_none());
    assert_eq!(e.unknown_mark_from_ms, SIGNAL);
    assert_eq!(e.first_complete_minute_start_ms, SIGNAL + 60_000);
    assert_eq!(e.first_complete_hour_start_ms, SIGNAL + HOUR);
    assert!(session.resolve(resolve(SIGNAL + 351, None)).is_err());
}

#[test]
fn short_proxy_rounds_adversely_and_fee_is_positive() {
    let mut session = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Short,
        &costs(),
    );
    let e = session
        .resolve(resolve(SIGNAL + 350, None))
        .unwrap()
        .entry
        .unwrap();
    assert_eq!(e.price_proxy, d("93.95"));
    assert_eq!(e.limit_price, d("93.82"));
    assert_eq!(e.stop, d("98.40"));
    assert_eq!(e.f2_profit, Some(d("85.05")));
    assert_eq!(e.open_fee_per_base, d("0.0516725"));
}

#[test]
fn explicit_point_must_be_known_at_model_time_and_never_uses_mark_as_contract() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut point = price_point("104.10");
    let r = session
        .resolve(resolve(SIGNAL + 350, Some(&point)))
        .unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Pending);
    assert_eq!(r.reason, Some(ScreenEntryReason::PriceUnavailable));
    assert!(r.entry.is_none());
    let r = session
        .resolve(resolve(SIGNAL + 351, Some(&point)))
        .unwrap();
    let e = r.entry.unwrap();
    assert_eq!(e.price_proxy, d("104.16"));
    assert_eq!(e.model_available_ms, SIGNAL + 351);
    assert_eq!(e.point.unwrap(), point);
    assert!(!r.execution_verified);

    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    point.kind = CandleKind::Mark;
    assert!(
        session
            .resolve(resolve(SIGNAL + 351, Some(&point)))
            .is_err()
    );
}

#[test]
fn missing_and_stale_price_cannot_be_filled_at_deadline() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut point = price_point("104");
    point.effective_at_ms -= 1;
    let r = session
        .resolve(resolve(SIGNAL + 351, Some(&point)))
        .unwrap();
    assert_eq!(r.reason, Some(ScreenEntryReason::PriceTimeMismatch));
    assert_eq!(r.outcome, ScreenEntryOutcome::Pending);
    let r = session.resolve(resolve(SIGNAL + 1999, None)).unwrap();
    assert_eq!(r.reason, Some(ScreenEntryReason::PriceUnavailable));
    let r = session
        .resolve(resolve(SIGNAL + 2000, Some(&price_point("104"))))
        .unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Unknown);
    assert_eq!(r.reason, Some(ScreenEntryReason::DeadlineExpired));
    assert!(r.entry.is_none());
    assert!(
        session
            .resolve(resolve(SIGNAL + 2001, Some(&price_point("104"))))
            .is_err()
    );
}

#[test]
fn adverse_limit_rejects_price_instead_of_clamping_to_limit() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let r = session
        .resolve(resolve(SIGNAL + 351, Some(&price_point("105"))))
        .unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Skipped);
    assert_eq!(r.reason, Some(ScreenEntryReason::LimitExceeded));
    assert!(r.entry.is_none());

    let mut c = costs();
    c.adverse_fraction = d("0.01");
    let mut session = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Short,
        &c,
    );
    let r = session.resolve(resolve(SIGNAL + 350, None)).unwrap();
    assert_eq!(r.reason, Some(ScreenEntryReason::LimitExceeded));
    assert!(r.entry.is_none());
}

#[test]
fn equality_at_rounded_limit_is_allowed_and_stop_is_not_refitted() {
    let mut c = costs();
    c.adverse_fraction = Decimal::ZERO;
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &c,
    );
    let e = session
        .resolve(resolve(SIGNAL + 351, Some(&price_point("104.20"))))
        .unwrap()
        .entry
        .unwrap();
    assert_eq!(e.price_proxy, e.limit_price);
    assert_eq!(e.stop, d("99.70"));
    assert_eq!(e.f2_profit, Some(d("113.20")));
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Short,
        &c,
    );
    let r = session
        .resolve(resolve(SIGNAL + 351, Some(&price_point("93.81"))))
        .unwrap();
    assert_eq!(r.reason, Some(ScreenEntryReason::LimitExceeded));
    assert!(r.entry.is_none());
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &c,
    );
    let r = session
        .resolve(resolve(SIGNAL + 351, Some(&price_point("99.70"))))
        .unwrap();
    assert_eq!(r.reason, Some(ScreenEntryReason::InvalidRiskGeometry));
    assert!(r.entry.is_none());
}

#[test]
fn unavailable_point_body_cannot_change_report_and_registration_cannot_be_late() {
    let mut a = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut b = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut point = price_point("104.10");
    let first = a.resolve(resolve(SIGNAL + 350, Some(&point))).unwrap();
    point.price = d("-1");
    point.kind = CandleKind::Mark;
    point.symbol = "BTCUSDT".into();
    point.receipt.clear();
    let second = b.resolve(resolve(SIGNAL + 350, Some(&point))).unwrap();
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );

    let mut late = scenario(ScreenEntryPriceModel::ReferenceProxy);
    late.registered_at_ms = BASE + 1;
    assert!(
        create_screen_entries(
            "ETHUSDT",
            DatasetAvailability::RestReceipt,
            BASE,
            ScreenLatency::Ms250,
            late
        )
        .is_err()
    );
}

#[test]
fn pending_entry_prevents_advancing_and_clock_cannot_reverse() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    session.resolve(resolve(SIGNAL + 350, None)).unwrap();
    let c = bar(21, "106", "103", "105", false);
    let m = bar(21, "106", "103", "105", true);
    assert!(
        session
            .observe(ScreenCandidateInput {
                expected_start_ms: SIGNAL,
                decision_at_ms: c.available_at_ms,
                contract: Some(&c),
                mark: Some(&m),
                costs: Some(&costs()),
                exposure: TrendExposure::Flat,
            })
            .is_err()
    );

    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    session.resolve(resolve(SIGNAL + 350, None)).unwrap();
    assert!(session.resolve(resolve(SIGNAL + 349, None)).is_err());
}

#[test]
fn scenario_resolution_at_deadline_does_not_create_late_reference_fill() {
    let mut session = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Long,
        &costs(),
    );
    let r = session.resolve(resolve(SIGNAL + 2000, None)).unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Unknown);
    assert_eq!(r.reason, Some(ScreenEntryReason::DeadlineExpired));
    assert!(r.entry.is_none());
}

#[test]
fn reference_model_cannot_be_replaced_with_a_later_observed_price() {
    let mut a = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut b = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Long,
        &costs(),
    );
    let first = a.resolve(resolve(SIGNAL + 351, None)).unwrap();
    let second = b
        .resolve(resolve(SIGNAL + 351, Some(&price_point("500"))))
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.entry.unwrap().price_proxy, d("104.06"));
}

#[test]
fn after_unknown_resolution_new_hour_respects_explicit_exposure() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let r = session.resolve(resolve(SIGNAL + 2000, None)).unwrap();
    assert_eq!(r.outcome, ScreenEntryOutcome::Unknown);
    let c = bar(21, "110", "105", "109", false);
    let m = bar(21, "110", "105", "109", true);
    let r = session
        .observe(ScreenCandidateInput {
            expected_start_ms: SIGNAL,
            decision_at_ms: c.available_at_ms,
            contract: Some(&c),
            mark: Some(&m),
            costs: Some(&costs()),
            exposure: TrendExposure::Unknown,
        })
        .unwrap();
    assert_eq!(
        r.skip,
        Some(futures_lab::ScreenCandidateSkip::Trend(
            futures_lab::TrendDisposition::ExposureBlocked
        ))
    );
    assert!(r.candidate.is_none());
}

#[test]
fn conditional_entry_does_not_make_partial_bar_extremes_usable() {
    use futures_lab::{
        CandleInterval, ScreenBarRequest, ScreenLiquidation, ScreenOpenPosition, ScreenStatus,
        ScreenUnknown, assess_screen_bar,
    };
    let terms = costs();
    let mut session = warm(
        ScreenEntryPriceModel::ReferenceProxy,
        PositionSide::Long,
        &terms,
    );
    let r = session.resolve(resolve(SIGNAL + 350, None)).unwrap();
    let e = r.entry.unwrap();
    let c = r.candidate.candidate.unwrap();
    let p = ScreenOpenPosition {
        side: e.side,
        quantity: Decimal::ONE,
        entry_price: e.price_proxy,
        signal_effective_ms: c.signal_effective_ms,
        signal_available_ms: c.signal_available_ms,
        entry_decision_ms: c.decision_at_ms,
        first_fill_effective_ms: e.modeled_effective_ms,
        first_fill_available_ms: e.model_available_ms,
        stop: e.stop,
        profit: e.f2_profit,
    };
    let mark = Candle {
        start_ms: SIGNAL,
        effective_at_ms: SIGNAL + 60_000,
        available_at_ms: SIGNAL + 60_001,
        values: CandleValues {
            open: d("104"),
            high: d("116"),
            low: d("98"),
            close: d("105"),
            volume_base: None,
            turnover_quote: None,
        },
        receipt: "fixture-partial-minute".into(),
    };
    let request = ScreenBarRequest {
        symbol: "ETHUSDT",
        availability: DatasetAvailability::SyntheticFixture,
        kind: CandleKind::Mark,
        interval: CandleInterval::Minute,
        expected_start_ms: SIGNAL,
        as_of_ms: mark.available_at_ms,
        bar: Some(&mark),
        position: &p,
        costs: Some(&terms),
        liquidation: &ScreenLiquidation::Unknown,
    };
    let result = assess_screen_bar(request).unwrap();
    assert_eq!(result.status, ScreenStatus::Unknown);
    assert_eq!(result.unknown, Some(ScreenUnknown::PositionNotKnownAtOpen));
    assert!(result.paths.is_empty());
    assert_eq!(e.first_complete_minute_start_ms, SIGNAL + 60_000);
}

#[test]
fn price_known_before_its_effective_time_and_wrong_symbol_fail_closed() {
    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    let mut point = price_point("104");
    point.available_at_ms = point.effective_at_ms - 1;
    assert!(
        session
            .resolve(resolve(SIGNAL + 350, Some(&point)))
            .is_err()
    );
    point.available_at_ms = SIGNAL + 351;
    assert!(
        session
            .resolve(resolve(SIGNAL + 351, Some(&point)))
            .is_err()
    );

    let mut session = warm(
        ScreenEntryPriceModel::TimedContractProxy,
        PositionSide::Long,
        &costs(),
    );
    point.symbol = "BTCUSDT".into();
    assert!(
        session
            .resolve(resolve(SIGNAL + 351, Some(&point)))
            .is_err()
    );
}
