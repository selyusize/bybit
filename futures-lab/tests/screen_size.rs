use futures_lab::{
    Candle, CandleValues, DatasetAvailability, EvidenceKind, FeeRates, FundingInterval,
    InstrumentSpec, LiquidationBoundary, MarginStatus, PositionSide, RiskSchedule, RiskTier,
    ScreenCandidateInput, ScreenCandidateReport, ScreenCosts, ScreenEntryPriceModel,
    ScreenEntryScenario, ScreenLatency, ScreenSizingCandidate, ScreenSizingCapital,
    ScreenSizingDisposition, ScreenSizingReason, ScreenSizingRequest, ScreenSizingUnknown,
    TermVersion, TradingTerms, TrendExposure, assess_screen_size, create_screen_candidates,
};
use rust_decimal::Decimal;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 500_000 * HOUR;
const SIGNAL: u64 = BASE + 21 * HOUR;
const DECISION: u64 = SIGNAL + 100;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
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

fn bar(base: u64, index: u64, high: &str, low: &str, close: &str, mark: bool) -> Candle {
    let start_ms = base + index * HOUR;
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

fn candidate_at(base: u64, side: PositionSide, cost: &ScreenCosts) -> ScreenCandidateReport {
    let mut session = create_screen_candidates(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        base,
        ScreenLatency::Ms250,
    )
    .unwrap();
    let mut r = None;
    for i in 0..21 {
        let (h, l, c) = if i == 20 {
            match side {
                PositionSide::Long => ("105", "100", "104"),
                PositionSide::Short => ("95", "94", "94"),
            }
        } else {
            ("101", "99", "100")
        };
        let contract = bar(base, i, h, l, c, false);
        let mark = bar(base, i, h, l, c, true);
        r = Some(
            session
                .observe(ScreenCandidateInput {
                    expected_start_ms: contract.start_ms,
                    decision_at_ms: contract.available_at_ms,
                    contract: Some(&contract),
                    mark: Some(&mark),
                    costs: Some(cost),
                    exposure: TrendExposure::Flat,
                })
                .unwrap(),
        );
    }
    r.unwrap()
}

fn candidate(side: PositionSide) -> ScreenCandidateReport {
    candidate_at(BASE, side, &costs())
}

fn scenario() -> ScreenEntryScenario {
    ScreenEntryScenario {
        source_ref: "reference-proxy".into(),
        registered_at_ms: BASE - 1,
        price_model: ScreenEntryPriceModel::ReferenceProxy,
    }
}

fn version<T>(value: T) -> TermVersion<T> {
    TermVersion {
        revision: 1,
        effective_from_ms: BASE - 1,
        effective_until_ms: BASE + 30 * 24 * HOUR,
        available_at_ms: BASE - 1,
        source_ref: "registered-terms".into(),
        evidence: EvidenceKind::Scenario,
        value,
    }
}

fn spec() -> TermVersion<InstrumentSpec> {
    version(InstrumentSpec {
        symbol: "ETHUSDT".into(),
        contract_type: "LinearPerpetual".into(),
        status: "Trading".into(),
        quote_coin: "USDT".into(),
        settle_coin: "USDT".into(),
        launch_time_ms: BASE - 1000,
        delivery_time_ms: 0,
        min_price: d("0.01"),
        max_price: d("100000"),
        tick_size: d("0.01"),
        min_qty: d("0.01"),
        qty_step: d("0.01"),
        min_notional: d("1"),
        max_market_qty: d("100"),
        min_leverage: d("1"),
        max_leverage: d("50"),
        leverage_step: d("0.1"),
        funding_interval_minutes: 480,
        upper_funding_rate: d("0.0001"),
        lower_funding_rate: d("-0.0001"),
    })
}

fn tier(id: u64, limit: &str, mm: &str, lev: &str, deduction: &str) -> RiskTier {
    RiskTier {
        id,
        symbol: "ETHUSDT".into(),
        limit_notional: d(limit),
        maintenance_margin_percent: d(mm),
        initial_margin_percent: d("100") / d(lev),
        lowest: id == 1,
        max_leverage: d(lev),
        maintenance_margin_deduction: d(deduction),
    }
}

fn terms() -> TradingTerms {
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    t.append_fee(version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    }))
    .unwrap();
    t.append_tier(version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    }))
    .unwrap();
    t.append_interval(version(FundingInterval {
        minutes: 480,
        anchor_ms: BASE,
    }))
    .unwrap();
    t
}

fn capital() -> ScreenSizingCapital {
    ScreenSizingCapital {
        source_ref: "virtual-flat-capital".into(),
        effective_at_ms: DECISION,
        available_at_ms: DECISION,
        day_start_ms: DECISION / 86_400_000 * 86_400_000,
        day_start_available_ms: DECISION / 86_400_000 * 86_400_000,
        conservative_equity: d("100"),
        day_start_equity: d("100"),
        free_balance: d("100"),
    }
}

fn request<'a>(
    c: &'a ScreenCandidateReport,
    s: &'a ScreenEntryScenario,
    spec: Option<&'a TermVersion<InstrumentSpec>>,
    terms: &'a TradingTerms,
    capital: Option<&'a ScreenSizingCapital>,
) -> ScreenSizingRequest<'a> {
    ScreenSizingRequest {
        candidate: ScreenSizingCandidate::Actual {
            row: c,
            scenario: s,
        },
        spec,
        terms,
        capital,
    }
}

#[test]
fn conditional_grid_uses_known_reference_before_entry_and_no_depth_claim() {
    let c = candidate(PositionSide::Long);
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.disposition, ScreenSizingDisposition::ConditionalQuantity);
    assert_eq!(r.loss_budget, Some(d("0.25")));
    assert_eq!(r.required_free_reserve, Some(d("20")));
    assert_eq!(r.leverage, d("1"));
    assert!(!r.execution_verified);
    assert!(!r.risk_verified);
    assert!(!r.depth_verified);
    assert!(!r.confirmation_eligible);
    let prices = r.prices.unwrap();
    assert_eq!(prices.entry_proxy, d("104.06"));
    assert_eq!(prices.exit_proxy, d("99.65"));
    assert_eq!(prices.stop, d("99.70"));
    assert_eq!(r.funding.unwrap().settlement_count, 21);
    let q = r.selected.unwrap();
    assert_eq!(q.quantity, d("0.05"));
    assert_eq!(q.entry_notional, d("5.203"));
    assert_eq!(q.price_loss, d("0.2205"));
    assert_eq!(q.funding_reserve, d("0.0109263"));
    assert_eq!(q.total_loss, d("0.237028325"));
    assert_eq!(q.initial_margin, q.entry_notional);
    assert_eq!(
        q.current_margin.unwrap().boundary,
        LiquidationBoundary::NoPositiveLong
    );
    assert_eq!(q.stressed_margin.unwrap().status, MarginStatus::WithinModel);
    assert!(
        r.next_rejected
            .unwrap()
            .reasons
            .contains(&ScreenSizingReason::LossBudget)
    );
}

#[test]
fn short_reserve_is_not_a_second_fee_and_size_stays_conditional() {
    let c = candidate(PositionSide::Short);
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    let q = r.selected.unwrap();
    assert_eq!(q.quantity, d("0.05"));
    assert!(q.close_reserve > q.exit_fee);
    assert_eq!(q.close_reserve, q.entry_notional * d("2") * d("0.00055"));
    assert_eq!(
        q.total_loss,
        q.price_loss + q.open_fee + q.exit_fee + q.funding_reserve
    );
    assert_eq!(
        q.free_after_reservations,
        d("100") - q.open_fee - q.initial_margin - q.close_reserve - q.funding_reserve
    );
    assert!(matches!(
        q.current_margin.unwrap().boundary,
        LiquidationBoundary::Positive { .. }
    ));
    assert!(!r.risk_verified);
}

#[test]
fn minimum_notional_on_exit_blocks_candidate_and_day_budget_does_not_increase() {
    let c = candidate(PositionSide::Long);
    let mut s = spec();
    s.value.min_notional = d("5");
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.disposition, ScreenSizingDisposition::SkipSize);
    assert_eq!(r.minimum_quantity, Some(d("0.06")));
    assert!(r.selected.is_none());
    assert!(
        r.minimum_probe
            .unwrap()
            .reasons
            .contains(&ScreenSizingReason::LossBudget)
    );
    let mut cap = capital();
    cap.day_start_equity = d("50");
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.loss_budget, Some(d("0.125")));
    assert_eq!(r.selected.unwrap().quantity, d("0.02"));
}

#[test]
fn future_spec_and_capital_are_unknown_without_disclosing_payload() {
    let c = candidate(PositionSide::Long);
    let mut s = spec();
    s.available_at_ms = DECISION + 1;
    let a = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(a.unknown, Some(ScreenSizingUnknown::SpecUnavailable));
    s.value.min_qty = d("-1");
    s.source_ref.clear();
    let b = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_vec(&a).unwrap(),
        serde_json::to_vec(&b).unwrap()
    );
    let mut cap = capital();
    cap.available_at_ms = DECISION + 1;
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::CapitalUnavailable));
    assert!(r.selected.is_none());
}

#[test]
fn unknown_fee_tier_and_funding_are_not_zero() {
    let c = candidate(PositionSide::Long);
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::FeeTerms));
    t.append_fee(version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    }))
    .unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::TierTerms));
    t.append_tier(version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    }))
    .unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::FundingTerms));
    assert!(r.selected.is_none());
    assert!(r.funding.is_none());
}

#[test]
fn later_revision_not_known_to_decision_does_not_change_prefix() {
    let c = candidate(PositionSide::Long);
    let mut t = terms();
    let a = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    let mut late = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.01"),
    });
    late.revision = 2;
    late.available_at_ms = DECISION + 1;
    t.append_fee(late).unwrap();
    let b = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_vec(&a).unwrap(),
        serde_json::to_vec(&b).unwrap()
    );
}

#[test]
fn future_known_tier_change_and_future_fee_not_covered_are_unknown() {
    let c = candidate(PositionSide::Long);
    let mut t = terms();
    let mut v = version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "1", "50", "0")],
    });
    v.revision = 2;
    v.effective_from_ms = DECISION + HOUR;
    v.available_at_ms = DECISION;
    t.append_tier(v).unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::TierScheduleChanges));
    let mut t = terms();
    let mut v = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.001"),
    });
    v.revision = 2;
    v.effective_from_ms = DECISION + HOUR;
    v.available_at_ms = DECISION;
    t.append_fee(v).unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::FeeMismatch));
}

#[test]
fn free_reserve_market_cap_and_one_times_leverage_are_independent() {
    let c = candidate(PositionSide::Long);
    let mut cap = capital();
    cap.free_balance = d("24");
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.selected.unwrap().quantity, d("0.03"));
    let mut s = spec();
    s.value.max_market_qty = d("0.02");
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.selected.unwrap().quantity, d("0.02"));
    let mut s = spec();
    s.value.min_leverage = d("2");
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.disposition, ScreenSizingDisposition::SkipSize);
    assert!(
        r.minimum_probe
            .unwrap()
            .reasons
            .contains(&ScreenSizingReason::LeverageUnsupported)
    );
}

#[test]
fn scenario_clock_cannot_turn_future_timed_contract_price_into_sizing_input() {
    let c = candidate(PositionSide::Long);
    let mut s = scenario();
    s.price_model = ScreenEntryPriceModel::TimedContractProxy;
    let r = assess_screen_size(request(&c, &s, Some(&spec()), &terms(), Some(&capital()))).unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::UnsupportedPriceModel));
    assert!(r.selected.is_none());
}

#[test]
fn historical_margin_before_supported_model_is_unknown() {
    let base = 1_734_307_200_000;
    let mut cost = costs();
    cost.available_at_ms = base - 1;
    let c = candidate_at(base, PositionSide::Long, &cost);
    let mut scen = scenario();
    scen.registered_at_ms = base - 1;
    let mut s = spec();
    s.effective_from_ms = base - 1;
    s.available_at_ms = base - 1;
    s.effective_until_ms = base + 30 * 24 * HOUR;
    s.value.launch_time_ms = base - 1000;
    let mut cap = capital();
    cap.effective_at_ms = base + 21 * HOUR + 100;
    cap.available_at_ms = cap.effective_at_ms;
    cap.day_start_ms = cap.effective_at_ms / 86_400_000 * 86_400_000;
    cap.day_start_available_ms = cap.day_start_ms;
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    let mut fee = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    });
    fee.effective_from_ms = base - 1;
    fee.available_at_ms = base - 1;
    fee.effective_until_ms = base + 30 * 24 * HOUR;
    t.append_fee(fee).unwrap();
    let mut tier = version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    });
    tier.effective_from_ms = base - 1;
    tier.available_at_ms = base - 1;
    tier.effective_until_ms = base + 30 * 24 * HOUR;
    t.append_tier(tier).unwrap();
    let mut interval = version(FundingInterval {
        minutes: 480,
        anchor_ms: base,
    });
    interval.effective_from_ms = base - 1;
    interval.available_at_ms = base - 1;
    interval.effective_until_ms = base + 30 * 24 * HOUR;
    t.append_interval(interval).unwrap();
    let r = assess_screen_size(request(&c, &scen, Some(&s), &t, Some(&cap))).unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::UnsupportedMarginModel));
    assert!(r.selected.is_none());
}

#[test]
fn known_funding_interval_change_counts_settlements_and_reserves_absolute_bound() {
    let c = candidate(PositionSide::Long);
    let mut t = terms();
    let mut interval = version(FundingInterval {
        minutes: 60,
        anchor_ms: BASE,
    });
    interval.revision = 2;
    interval.effective_from_ms = SIGNAL + 3 * HOUR; // next anchored 8h settlement
    interval.available_at_ms = DECISION;
    t.append_interval(interval).unwrap();
    let mut s = spec();
    s.value.lower_funding_rate = d("-0.0002");
    let r = assess_screen_size(request(&c, &scenario(), Some(&s), &t, Some(&capital()))).unwrap();
    let f = r.funding.unwrap();
    assert_eq!(f.absolute_rate_bound, d("0.0002"));
    assert_eq!(f.settlement_count, 166);
    assert_eq!(f.interval_terms.len(), 2);
    let q = r.selected.unwrap();
    assert_eq!(
        q.funding_reserve,
        q.quantity * f.mark_proxy * d("0.0002") * Decimal::from(166)
    );
    assert!(q.quantity < d("0.05"));
}

#[test]
fn future_schedule_gap_and_current_snapshot_spec_cannot_be_substituted() {
    let c = candidate(PositionSide::Long);
    let mut s = spec();
    s.evidence = EvidenceKind::CurrentSnapshot;
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&s),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::SpecUnavailable));
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    t.append_fee(version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    }))
    .unwrap();
    t.append_tier(version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    }))
    .unwrap();
    let mut interval = version(FundingInterval {
        minutes: 480,
        anchor_ms: BASE,
    });
    interval.effective_until_ms = DECISION + HOUR;
    t.append_interval(interval).unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::FundingTerms));
    assert!(r.funding.is_none());
}

#[test]
fn tier_coverage_and_liquidation_buffer_are_not_assumed_safe() {
    let c = candidate(PositionSide::Short);
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    t.append_fee(version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    }))
    .unwrap();
    t.append_tier(version(RiskSchedule {
        tiers: vec![tier(1, "0.01", "0.5", "50", "0")],
    }))
    .unwrap();
    t.append_interval(version(FundingInterval {
        minutes: 480,
        anchor_ms: BASE,
    }))
    .unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::TierCoverage));
    assert!(r.selected.is_none());
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    t.append_fee(version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    }))
    .unwrap();
    t.append_tier(version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "99", "1", "0")],
    }))
    .unwrap();
    t.append_interval(version(FundingInterval {
        minutes: 480,
        anchor_ms: BASE,
    }))
    .unwrap();
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &t,
        Some(&capital()),
    ))
    .unwrap();
    assert_eq!(r.disposition, ScreenSizingDisposition::SkipSize);
    let reasons = r.minimum_probe.unwrap().reasons;
    assert!(reasons.contains(&ScreenSizingReason::LiquidationBuffer));
    assert!(reasons.contains(&ScreenSizingReason::StressMark));
}

#[test]
fn actual_reference_price_model_and_screen_size_have_identical_conditional_price() {
    let c = candidate(PositionSide::Long);
    let size = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&capital()),
    ))
    .unwrap();
    let mut session = futures_lab::create_screen_entries(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        BASE,
        ScreenLatency::Ms250,
        scenario(),
    )
    .unwrap();
    for index in 0..21 {
        let (h, l, close) = if index == 20 {
            ("105", "100", "104")
        } else {
            ("101", "99", "100")
        };
        let contract = bar(BASE, index, h, l, close, false);
        let mark = bar(BASE, index, h, l, close, true);
        session
            .observe(ScreenCandidateInput {
                expected_start_ms: contract.start_ms,
                decision_at_ms: contract.available_at_ms,
                contract: Some(&contract),
                mark: Some(&mark),
                costs: Some(&costs()),
                exposure: TrendExposure::Flat,
            })
            .unwrap();
    }
    let entry = session
        .resolve(futures_lab::ScreenEntryInput {
            as_of_ms: SIGNAL + 350,
            price: None,
        })
        .unwrap()
        .entry
        .unwrap();
    assert_eq!(entry.price_proxy, size.prices.unwrap().entry_proxy);
    assert_eq!(
        entry.open_fee_per_base * size.selected.as_ref().unwrap().quantity,
        size.selected.unwrap().open_fee
    );
}

const ABASE: u64 = 489_000 * HOUR;
const ASIGNAL: u64 = ABASE + 21 * HOUR;
const SNAPSHOT: u64 = ABASE + 30 * HOUR;

fn archive_fixture() -> (
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    ScreenEntryScenario,
) {
    archive_fixture_for(PositionSide::Long)
}

fn archive_fixture_for(
    side: PositionSide,
) -> (
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    ScreenEntryScenario,
) {
    archive_mark_fixture(side, MarkCase::Normal)
}

#[derive(Clone, Copy)]
enum MarkCase {
    Normal,
    Ambiguous,
    MissingHour,
    LateHour,
    MinuteOnly,
    ExcludedHour,
    ChangedSuffix,
    QuietThenGap,
    F2ProfitOnly,
    ContractGap,
    HoldingBoundary,
    Minutes,
    MinutesSuffix,
    MinutesExcluded,
    MinutesConflict,
    Funding,
    FundingLate,
    FundingMissingMark,
    FundingNegative,
    FundingConflict,
    FundingFutureRate,
    FundingDelayed,
    FundingMinute,
    Channel,
    ChannelEquality,
    ChannelGap,
    ChannelF2Prior,
    ChannelFunding,
    ChannelHolding,
    ChannelHoldingMissing,
    Financial,
    FinancialLate,
    FinancialSmall,
    FinancialQuiet,
}

fn archive_mark_fixture(
    side: PositionSide,
    case: MarkCase,
) -> (
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    ScreenEntryScenario,
) {
    use futures_lab::{
        DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind, DatasetSpec,
        ScreenArchiveClock, ScreenArchiveRequest, read_dataset, seal_dataset,
    };
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Preparation;
    std::fs::create_dir(dir.path().join(partition.path_name())).unwrap();
    let hours = if matches!(
        case,
        MarkCase::HoldingBoundary | MarkCase::ChannelHolding | MarkCase::ChannelHoldingMissing
    ) {
        192
    } else if matches!(case, MarkCase::FinancialQuiet) {
        26
    } else {
        24
    };
    let snapshot = if matches!(
        case,
        MarkCase::HoldingBoundary | MarkCase::ChannelHolding | MarkCase::ChannelHoldingMissing
    ) {
        ABASE + (hours + 6) * HOUR
    } else {
        SNAPSHOT
    };
    let rows=(0..hours).flat_map(|i|{
        let (h,l,c)=match (i,side) {
            (20, PositionSide::Long)=>("105","100","104"),
            (21, PositionSide::Long)=>("107","103","106"),
            (20, PositionSide::Short)=>("95","94","94"),
            (21, PositionSide::Short)=>("94","90","92"),
            (22, PositionSide::Long) if matches!(case,MarkCase::Channel|MarkCase::ChannelF2Prior|MarkCase::ChannelFunding|MarkCase::Financial|MarkCase::FinancialLate|MarkCase::FinancialSmall)=>("100","97","98"),
            (22, PositionSide::Short) if matches!(case,MarkCase::Channel|MarkCase::ChannelF2Prior|MarkCase::ChannelFunding|MarkCase::Financial|MarkCase::FinancialLate|MarkCase::FinancialSmall)=>("109","100","108"),
            (22, PositionSide::Long) if matches!(case,MarkCase::ChannelEquality)=>("100","99","99"),
            (22, PositionSide::Short) if matches!(case,MarkCase::ChannelEquality)=>("101","90","101"),
            (23, PositionSide::Long) if matches!(case,MarkCase::ChannelGap)=>("100","97","98"),
            (189, PositionSide::Long) if matches!(case,MarkCase::ChannelHolding)=>("100","97","98"),
            _=>("101","99","100"),
        };
        [false,true].into_iter().filter_map(move |mark|{
            if (i==188 && !mark && matches!(case,MarkCase::ChannelHoldingMissing)) || i==22 && (matches!(case, MarkCase::ExcludedHour | MarkCase::MinutesExcluded) || (mark && matches!(case, MarkCase::MissingHour | MarkCase::FundingMissingMark)) || (!mark && matches!(case, MarkCase::ContractGap | MarkCase::ChannelGap))) {
                return None;
            }
            let (o,h,l,c)=if mark && !matches!(case, MarkCase::Normal) {
                match i {
                    21 if side == PositionSide::Short => ("92","105","75","92"),
                    21 => ("106","115","90","106"),
                    189.. if matches!(case, MarkCase::HoldingBoundary | MarkCase::ChannelHolding | MarkCase::ChannelHoldingMissing) => ("104","114","90","104"),
                    22.. if matches!(case, MarkCase::HoldingBoundary | MarkCase::ChannelHolding | MarkCase::ChannelHoldingMissing) => ("104","105","103","104"),
                    22 if matches!(case, MarkCase::Funding | MarkCase::FundingLate | MarkCase::FundingMissingMark | MarkCase::FundingNegative | MarkCase::FundingConflict | MarkCase::FundingFutureRate | MarkCase::FundingDelayed | MarkCase::FundingMinute) => if side == PositionSide::Long { ("104","108","102","105") } else { ("94","95","92","94") },
                    22.. if matches!(case,MarkCase::FinancialQuiet) => ("104","108","102","105"),
                    22 if matches!(case,MarkCase::ChannelF2Prior) => if side==PositionSide::Long {("104","114","102","110")} else {("94","95","73","80")},
                    22 if matches!(case,MarkCase::Channel|MarkCase::ChannelEquality|MarkCase::ChannelGap|MarkCase::ChannelFunding|MarkCase::Financial|MarkCase::FinancialLate|MarkCase::FinancialSmall) => if side==PositionSide::Long {("104","108","102","105")} else {("94","95","92","94")},
                    22 if side == PositionSide::Short => ("94","103","73","94"),
                    22 if matches!(case, MarkCase::QuietThenGap) => ("104","108","102","105"),
                    22 if matches!(case, MarkCase::F2ProfitOnly) => ("104","114","102","110"),
                    22 => ("104","114","98","104"),
                    23 if matches!(case, MarkCase::FundingNegative) => if side == PositionSide::Long { ("104","108","102","105") } else { ("94","95","92","94") },
                    23 if matches!(case, MarkCase::ChangedSuffix) => ("105","108","102","105"),
                    23 => ("90","94","89","92"),
                    _ => (c,h,l,c),
                }
            } else {(c,h,l,c)};
            let end = if mark && i==22 && matches!(case, MarkCase::MinuteOnly) {ABASE+i*HOUR+60_000} else {ABASE+(i+1)*HOUR};
            Some(DatasetRecord{
                source_ref:format!("fixture-{i}-{mark}"),source_sha256:"a".repeat(64),sequence:i+1,symbol:"ETHUSDT".into(),
                kind:if mark{DatasetRecordKind::MarkCandle}else{DatasetRecordKind::ContractCandle},
                start_ms:ABASE+i*HOUR,effective_at_ms:end,available_at_ms:if mark && i==22 && matches!(case, MarkCase::LateHour) {snapshot+1000} else {snapshot},
                payload:if mark{json!({"open":o,"high":h,"low":l,"close":c})}else{json!({"open":o,"high":h,"low":l,"close":c,"volume_base":"1","turnover_quote":"100"})},
            })
        })
    });
    let minutes = (0..180).filter_map(|i| {
        if !matches!(
            case,
            MarkCase::Minutes
                | MarkCase::MinutesSuffix
                | MarkCase::MinutesExcluded
                | MarkCase::MinutesConflict
                | MarkCase::FundingMinute
        ) || i == 2
            || (i == 65 && matches!(case, MarkCase::MinutesExcluded))
        {
            return None;
        }
        let (o, h, l, c) = match i {
            0 => ("104", "115", "90", "104"),
            3 => ("104", "114", "98", "104"),
            4 => ("90", "94", "89", "90"),
            60.. if matches!(case, MarkCase::MinutesSuffix) => ("90", "94", "89", "90"),
            _ => ("104", "105", "103", "104"),
        };
        let start = ASIGNAL + i * 60_000;
        Some(DatasetRecord {
            source_ref: format!("minute-{i}"),
            source_sha256: "b".repeat(64),
            sequence: i + 1,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::MarkCandle,
            start_ms: start,
            effective_at_ms: start + 60_000,
            available_at_ms: if i == 5 { snapshot + 1 } else { snapshot },
            payload: json!({"open":o,"high":h,"low":l,"close":c}),
        })
    });
    let previous_minute = matches!(case, MarkCase::FundingMinute).then(|| DatasetRecord {
        source_ref: "pre-signal-minute".into(),
        source_sha256: "b".repeat(64),
        sequence: 1,
        symbol: "ETHUSDT".into(),
        kind: DatasetRecordKind::MarkCandle,
        start_ms: ASIGNAL - 60_000,
        effective_at_ms: ASIGNAL,
        available_at_ms: snapshot,
        payload: json!({"open":"104","high":"106","low":"102","close":"104"}),
    });
    let conflict = matches!(case, MarkCase::MinutesConflict).then(|| DatasetRecord {
        source_ref: "conflicting-minute-3".into(),
        source_sha256: "c".repeat(64),
        sequence: 1,
        symbol: "ETHUSDT".into(),
        kind: DatasetRecordKind::MarkCandle,
        start_ms: ASIGNAL + 180_000,
        effective_at_ms: ASIGNAL + 240_000,
        available_at_ms: snapshot,
        payload: json!({"open":"104","high":"105","low":"103","close":"104"}),
    });
    let funding_records = (0..4).flat_map(|i| {
        let enabled = (i < 3
            && matches!(
                case,
                MarkCase::Funding
                    | MarkCase::FundingLate
                    | MarkCase::FundingMissingMark
                    | MarkCase::FundingNegative
                    | MarkCase::FundingConflict
                    | MarkCase::FundingFutureRate
                    | MarkCase::FundingDelayed
                    | MarkCase::FundingMinute
                    | MarkCase::ChannelFunding
            ))
            || (i == 1
                && matches!(
                    case,
                    MarkCase::Financial | MarkCase::FinancialLate | MarkCase::FinancialSmall
                ));
        let enabled = enabled || (matches!(case, MarkCase::FinancialQuiet) && matches!(i, 1 | 3));
        let at = ASIGNAL
            + i * if matches!(case, MarkCase::FundingDelayed) {
                HOUR / 2
            } else {
                HOUR
            };
        let rate = if matches!(case, MarkCase::Financial | MarkCase::FinancialLate) {
            "0.4"
        } else if matches!(case, MarkCase::FinancialSmall | MarkCase::FinancialQuiet) {
            "0.0001"
        } else if matches!(case, MarkCase::FundingNegative) {
            "-0.001"
        } else if matches!(case, MarkCase::FundingFutureRate) && i == 2 {
            "0.002"
        } else {
            "0.001"
        };
        let row = DatasetRecord {
            source_ref: format!("settled-{i}"),
            source_sha256: "d".repeat(64),
            sequence: i + 1,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::SettledFunding,
            start_ms: at,
            effective_at_ms: at,
            available_at_ms: if matches!(case, MarkCase::FundingLate | MarkCase::FinancialLate)
                && i == 1
            {
                snapshot + 1
            } else {
                snapshot
            },
            payload: json!({"settled_rate":rate}),
        };
        let estimate = DatasetRecord {
            source_ref: format!("estimate-{i}"),
            kind: DatasetRecordKind::FundingEstimate,
            payload: json!({"settled_rate":"0.9"}),
            ..row.clone()
        };
        let conflicting = DatasetRecord {
            source_ref: "conflicting-rate".into(),
            payload: json!({"settled_rate":"0.002"}),
            ..row.clone()
        };
        [
            enabled.then_some(row),
            enabled.then_some(estimate),
            (matches!(case, MarkCase::FundingConflict) && i == 1).then_some(conflicting),
        ]
        .into_iter()
        .flatten()
    });
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: ABASE,
            end_exclusive_ms: ABASE + hours * HOUR,
            exclusions: if matches!(case, MarkCase::ExcludedHour) {
                vec![futures_lab::DatasetRange {
                    start_ms: ASIGNAL + HOUR,
                    end_exclusive_ms: ASIGNAL + 2 * HOUR,
                }]
            } else if matches!(case, MarkCase::MinutesExcluded) {
                vec![futures_lab::DatasetRange {
                    start_ms: ASIGNAL + 65 * 60_000,
                    end_exclusive_ms: ASIGNAL + 66 * 60_000,
                }]
            } else {
                vec![]
            },
        },
        rows.chain(minutes)
            .chain(previous_minute)
            .chain(conflict)
            .chain(funding_records)
            .map(Ok),
    )
    .unwrap();
    let data = read_dataset(dir.path(), &pin).unwrap();
    let scenario = ScreenEntryScenario {
        registered_at_ms: snapshot + 1,
        ..scenario()
    };
    let config = ScreenArchiveRequest {
        symbol: "ETHUSDT".into(),
        start_ms: ABASE,
        end_exclusive_ms: ABASE + hours * HOUR,
        latency: ScreenLatency::Ms250,
        clock: ScreenArchiveClock {
            scenario_id: "assumed-clock".into(),
            registered_at_ms: snapshot + 1,
            archive_as_of_ms: snapshot,
            contract_delay_ms: 100,
            mark_delay_ms: 150,
            decision_delay_ms: 150,
        },
        run_as_of_ms: snapshot + 2,
    };
    (data, config, scenario)
}

#[test]
fn archived_candidate_size_retains_receipt_and_is_not_actual_admission() {
    use futures_lab::{ScreenArchiveInput, create_screen_archive_entries};
    let (data, config, scenario) = archive_fixture();
    let mut session = create_screen_archive_entries(&data, config, scenario.clone()).unwrap();
    let mut c = None;
    let mut terms_cost = costs();
    terms_cost.available_at_ms = ABASE - 1;
    for i in 0..21 {
        c = Some(
            session
                .observe(ScreenArchiveInput {
                    expected_start_ms: ABASE + i * HOUR,
                    costs: Some(&terms_cost),
                    exposure: TrendExposure::Flat,
                })
                .unwrap(),
        );
    }
    let c = c.unwrap();
    let mut s = spec();
    s.effective_from_ms = ABASE - 1;
    s.available_at_ms = ABASE - 1;
    s.effective_until_ms = ABASE + 30 * 24 * HOUR;
    s.value.launch_time_ms = ABASE - 1000;
    let mut cap = capital();
    cap.effective_at_ms = ASIGNAL + 150;
    cap.available_at_ms = cap.effective_at_ms;
    cap.day_start_ms = cap.effective_at_ms / 86_400_000 * 86_400_000;
    cap.day_start_available_ms = cap.day_start_ms;
    let mut t = TradingTerms::new("ETHUSDT").unwrap();
    let mut fee = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    });
    fee.effective_from_ms = ABASE - 1;
    fee.available_at_ms = ABASE - 1;
    fee.effective_until_ms = ABASE + 30 * 24 * HOUR;
    t.append_fee(fee).unwrap();
    let mut tier = version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    });
    tier.effective_from_ms = ABASE - 1;
    tier.available_at_ms = ABASE - 1;
    tier.effective_until_ms = ABASE + 30 * 24 * HOUR;
    t.append_tier(tier).unwrap();
    let mut interval = version(FundingInterval {
        minutes: 480,
        anchor_ms: ABASE,
    });
    interval.effective_from_ms = ABASE - 1;
    interval.available_at_ms = ABASE - 1;
    interval.effective_until_ms = ABASE + 30 * 24 * HOUR;
    t.append_interval(interval).unwrap();
    let req = ScreenSizingRequest {
        candidate: ScreenSizingCandidate::Archive {
            header: session.header(),
            row: &c,
        },
        spec: Some(&s),
        terms: &t,
        capital: Some(&cap),
    };
    let r = assess_screen_size(req).unwrap();
    assert!(r.assumed_archive_clock);
    assert!(!r.confirmation_eligible);
    assert_eq!(r.selected.unwrap().quantity, d("0.05"));
    assert_eq!(
        r.archive_candidate
            .unwrap()
            .contract_source
            .unwrap()
            .record
            .available_at_ms,
        SNAPSHOT
    );
    assert!(assess_screen_size(request(&c.row, &scenario, Some(&s), &t, Some(&cap))).is_err());
    let mut corrupt = c.clone();
    corrupt.clock.decision_delay_ms += 1;
    assert!(
        assess_screen_size(ScreenSizingRequest {
            candidate: ScreenSizingCandidate::Archive {
                header: session.header(),
                row: &corrupt
            },
            ..req
        })
        .is_err()
    );
}

#[test]
fn stale_capital_and_unavailable_daily_baseline_never_authorize_size() {
    let c = candidate(PositionSide::Long);
    let mut cap = capital();
    cap.effective_at_ms -= 1;
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::CapitalUnavailable));
    assert!(r.capital.is_none());
    let mut cap = capital();
    cap.day_start_available_ms = DECISION + 1;
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::CapitalUnavailable));
    let mut cap = capital();
    cap.day_start_ms -= 86_400_000;
    cap.day_start_available_ms = cap.day_start_ms;
    let r = assess_screen_size(request(
        &c,
        &scenario(),
        Some(&spec()),
        &terms(),
        Some(&cap),
    ))
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenSizingUnknown::CapitalUnavailable));
}

fn archive_position_inputs() -> (ScreenCosts, TermVersion<InstrumentSpec>, TradingTerms) {
    archive_position_inputs_with_interval(480)
}

fn archive_position_inputs_with_interval(
    minutes: u16,
) -> (ScreenCosts, TermVersion<InstrumentSpec>, TradingTerms) {
    let mut cost = costs();
    cost.available_at_ms = ABASE - 1;
    let mut spec = spec();
    spec.effective_from_ms = ABASE - 1;
    spec.available_at_ms = ABASE - 1;
    spec.effective_until_ms = ABASE + 30 * 24 * HOUR;
    spec.value.launch_time_ms = ABASE - 1000;
    spec.value.funding_interval_minutes = u32::from(minutes);
    let mut terms = TradingTerms::new("ETHUSDT").unwrap();
    let mut fee = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.00055"),
    });
    fee.effective_from_ms = ABASE - 1;
    fee.available_at_ms = ABASE - 1;
    fee.effective_until_ms = spec.effective_until_ms;
    terms.append_fee(fee).unwrap();
    let mut risk = version(RiskSchedule {
        tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
    });
    risk.effective_from_ms = ABASE - 1;
    risk.available_at_ms = ABASE - 1;
    risk.effective_until_ms = spec.effective_until_ms;
    terms.append_tier(risk).unwrap();
    let mut funding = version(FundingInterval {
        minutes,
        anchor_ms: ABASE,
    });
    funding.effective_from_ms = ABASE - 1;
    funding.available_at_ms = ABASE - 1;
    funding.effective_until_ms = spec.effective_until_ms;
    terms.append_interval(funding).unwrap();
    (cost, spec, terms)
}

fn account(balance: &str) -> futures_lab::ScreenArchiveAccountScenario {
    futures_lab::ScreenArchiveAccountScenario {
        source_ref: "registered-virtual-capital".into(),
        registered_at_ms: SNAPSHOT + 1,
        initial_balance: d(balance),
    }
}

fn position_warmup(
    session: &mut futures_lab::ScreenArchivePositionSession<'_>,
    cost: &ScreenCosts,
    spec: Option<&TermVersion<InstrumentSpec>>,
    terms: &TradingTerms,
) -> futures_lab::ScreenArchivePositionObservation {
    let mut last = None;
    for i in 0..21 {
        last = Some(
            session
                .observe(futures_lab::ScreenArchivePositionInput {
                    expected_start_ms: ABASE + i * HOUR,
                    costs: Some(cost),
                    spec,
                    terms,
                })
                .unwrap(),
        );
    }
    last.unwrap()
}

#[test]
fn archive_position_freezes_size_before_delay_and_blocks_add_on() {
    use futures_lab::{
        ScreenArchivePositionInput, ScreenEntryOutcome, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_fixture();
    let (cost, mut spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    let mut row = position_warmup(&mut session, &cost, Some(&spec), &terms);
    assert!(row.pending);
    assert_eq!(row.account, account("100"));
    assert_eq!(row.account, *session.account());
    let size = row.sizing.as_mut().unwrap();
    assert_eq!(size.selected.as_ref().unwrap().quantity, d("0.05"));
    size.selected.as_mut().unwrap().quantity = d("10");
    row.candidate.row.candidate.as_mut().unwrap().stop = d("1");
    spec.value.min_qty = d("99");
    let pending = session.resolve(ASIGNAL + 399).unwrap();
    assert_eq!(pending.entry.entry.outcome, ScreenEntryOutcome::Pending);
    assert!(pending.position.is_none());
    assert!(session.open_position().is_none());
    let open = session.resolve(ASIGNAL + 400).unwrap();
    assert_eq!(open.entry.entry.outcome, ScreenEntryOutcome::Conditional);
    let pos = open.position.as_ref().unwrap();
    assert_eq!(pos.quantity, d("0.05"));
    assert_eq!(pos.entry_price, d("104.06"));
    assert_eq!(pos.stop, d("99.7"));
    assert!(pos.profit.is_none());
    assert!(open.entry.entry.entry.as_ref().unwrap().f2_profit.is_some());
    assert_eq!(pos.first_fill_effective_ms, ASIGNAL + 400);
    assert_eq!(
        open.entry
            .entry
            .entry
            .as_ref()
            .unwrap()
            .unknown_mark_from_ms,
        ASIGNAL
    );
    assert!(!open.confirmation_eligible);
    assert_eq!(open.account, account("100"));
    assert_eq!(open.sizing.capital.as_ref().unwrap().free_balance, d("100"));
    assert!(!open.entry.entry.mark_path_verified);
    assert_eq!(
        open.sizing
            .archive_candidate
            .as_ref()
            .unwrap()
            .contract_source
            .as_ref()
            .unwrap()
            .record
            .available_at_ms,
        SNAPSHOT
    );
    let next = session
        .observe(ScreenArchivePositionInput {
            expected_start_ms: ASIGNAL,
            costs: Some(&cost),
            spec: Some(&spec),
            terms: &terms,
        })
        .unwrap();
    assert_eq!(next.candidate.row.exposure, TrendExposure::Unknown);
    assert!(next.candidate.row.candidate.is_none());
    assert!(next.sizing.is_none() && !next.pending && next.position_unresolved);
    assert_eq!(
        session
            .open_position()
            .unwrap()
            .position
            .as_ref()
            .unwrap()
            .quantity,
        d("0.05")
    );
}

#[test]
fn unknown_or_rejected_size_never_creates_pending_position() {
    use futures_lab::create_screen_archive_positions;
    let (data, config, scenario) = archive_fixture();
    let (cost, spec, terms) = archive_position_inputs();
    for (spec, balance, disposition) in [
        (None, "100", ScreenSizingDisposition::Unknown),
        (Some(&spec), "1", ScreenSizingDisposition::SkipSize),
    ] {
        let mut session = create_screen_archive_positions(
            &data,
            config.clone(),
            scenario.clone(),
            account(balance),
        )
        .unwrap();
        let row = position_warmup(&mut session, &cost, spec, &terms);
        assert_eq!(row.sizing.unwrap().disposition, disposition);
        assert!(!row.pending);
        assert!(session.open_position().is_none());
        assert!(session.resolve(ASIGNAL + 400).is_err());
    }
}

#[test]
fn expired_pending_never_opens_or_halts_next_flat_candidate() {
    use futures_lab::{
        ScreenArchivePositionInput, ScreenEntryOutcome, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_fixture();
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let expired = session.resolve(ASIGNAL + 2000).unwrap();
    assert_eq!(expired.entry.entry.outcome, ScreenEntryOutcome::Unknown);
    assert!(expired.position.is_none());
    assert!(session.open_position().is_none());
    let next = session
        .observe(ScreenArchivePositionInput {
            expected_start_ms: ASIGNAL,
            costs: Some(&cost),
            spec: Some(&spec),
            terms: &terms,
        })
        .unwrap();
    assert_eq!(next.candidate.row.exposure, TrendExposure::Flat);
    assert!(next.pending);
}

#[test]
fn pending_position_rejects_advancing_and_latches_error() {
    use futures_lab::{ScreenArchivePositionInput, create_screen_archive_positions};
    let (data, config, scenario) = archive_fixture();
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    assert!(
        session
            .observe(ScreenArchivePositionInput {
                expected_start_ms: ASIGNAL,
                costs: Some(&cost),
                spec: Some(&spec),
                terms: &terms,
            })
            .is_err()
    );
    assert!(session.resolve(ASIGNAL + 400).is_err());
    assert!(session.open_position().is_none());
}

#[test]
fn scenario_account_requires_positive_balance_and_registration_before_run() {
    use futures_lab::create_screen_archive_positions;
    let (data, config, scenario) = archive_fixture();
    assert!(
        create_screen_archive_positions(&data, config.clone(), scenario.clone(), account("0"))
            .is_err()
    );
    let mut late = account("100");
    late.registered_at_ms = config.run_as_of_ms + 1;
    assert!(create_screen_archive_positions(&data, config, scenario, late).is_err());
}

#[test]
fn short_position_preserves_frozen_reserve_and_duplicate_resolve_cannot_open_again() {
    use futures_lab::{ScreenEntryOutcome, create_screen_archive_positions};
    let (data, config, scenario) = archive_fixture_for(PositionSide::Short);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    let row = position_warmup(&mut session, &cost, Some(&spec), &terms);
    let quantity = row
        .sizing
        .as_ref()
        .unwrap()
        .selected
        .as_ref()
        .unwrap()
        .quantity;
    assert!(quantity > Decimal::ZERO);
    let result = session.resolve(ASIGNAL + 401).unwrap();
    assert_eq!(result.entry.entry.outcome, ScreenEntryOutcome::Conditional);
    let pos = result.position.as_ref().unwrap();
    let lot = result.sizing.selected.as_ref().unwrap();
    assert_eq!(pos.side, PositionSide::Short);
    assert_eq!(pos.quantity, quantity);
    assert_eq!(
        pos.entry_price,
        result.sizing.prices.as_ref().unwrap().entry_proxy
    );
    assert!(lot.close_reserve >= lot.exit_fee);
    assert!(lot.funding_reserve > Decimal::ZERO);
    assert_eq!(pos.first_fill_effective_ms, ASIGNAL + 400);
    assert_eq!(pos.first_fill_available_ms, ASIGNAL + 401);
    assert!(session.resolve(ASIGNAL + 402).is_err());
    assert_eq!(
        session.open_position().unwrap().position.as_ref().unwrap(),
        pos
    );
}

#[test]
fn rejected_size_can_advance_without_reusing_or_resetting_the_scenario_balance() {
    use futures_lab::{
        ScreenArchivePositionInput, ScreenSizingDisposition, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_fixture();
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    let prior = position_warmup(&mut session, &cost, None, &terms);
    assert_eq!(
        prior.sizing.unwrap().disposition,
        ScreenSizingDisposition::Unknown
    );
    let next = session
        .observe(ScreenArchivePositionInput {
            expected_start_ms: ASIGNAL,
            costs: Some(&cost),
            spec: Some(&spec),
            terms: &terms,
        })
        .unwrap();
    assert_eq!(next.candidate.row.exposure, TrendExposure::Flat);
    assert!(next.pending);
    assert_eq!(
        next.sizing.unwrap().capital.unwrap().conservative_equity,
        d("100")
    );
    assert_eq!(
        session
            .resolve(ASIGNAL + HOUR + 400)
            .unwrap()
            .position
            .unwrap()
            .entry_price,
        d("106.06")
    );
}

#[test]
fn first_partial_mark_bar_of_sized_position_is_unknown_even_if_stop_touched() {
    use futures_lab::{
        CandleInterval, CandleKind, ScreenBarRequest, ScreenLiquidation, ScreenStatus,
        ScreenUnknown, assess_screen_bar, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_fixture();
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let result = session.resolve(ASIGNAL + 400).unwrap();
    let pos = result.position.as_ref().unwrap();
    let b = bar(ABASE, 21, "110", "90", "104", true);
    let r = assess_screen_bar(ScreenBarRequest {
        symbol: "ETHUSDT",
        availability: DatasetAvailability::SyntheticFixture,
        kind: CandleKind::Mark,
        interval: CandleInterval::Hour,
        expected_start_ms: ASIGNAL,
        as_of_ms: b.available_at_ms,
        bar: Some(&b),
        position: pos,
        costs: Some(&cost),
        liquidation: &ScreenLiquidation::Unknown,
    })
    .unwrap();
    assert_eq!(r.status, ScreenStatus::Unknown);
    assert_eq!(r.unknown, Some(ScreenUnknown::PositionNotKnownAtOpen));
    assert!(r.paths.is_empty());
    assert_eq!(
        result
            .entry
            .entry
            .entry
            .as_ref()
            .unwrap()
            .first_complete_hour_start_ms,
        ASIGNAL + HOUR
    );
    assert_eq!(
        result
            .entry
            .entry
            .entry
            .as_ref()
            .unwrap()
            .first_complete_minute_start_ms,
        ASIGNAL + 60_000
    );
}

fn observe_archive_mark(
    session: &mut futures_lab::ScreenArchivePositionSession<'_>,
    start: u64,
    terms: &TradingTerms,
) -> futures_lab::ScreenArchivePositionObservation {
    session
        .observe(futures_lab::ScreenArchivePositionInput {
            expected_start_ms: start,
            costs: None,
            spec: None,
            terms,
        })
        .unwrap()
}

#[test]
fn archive_mark_paths_use_private_position_and_do_not_apply_partial_hour() {
    use futures_lab::{
        ScreenArchiveMarkGapReason, ScreenArchiveMarkVariantStatus, ScreenLiquidation,
        ScreenTriggerReason, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Ambiguous);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    let candidate = position_warmup(&mut session, &cost, Some(&spec), &terms);
    assert!(candidate.mark_path.is_none());
    session.resolve(ASIGNAL + 400).unwrap();
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    let path = first.mark_path.unwrap();
    assert_eq!(
        path.unknown_interval.as_ref().unwrap().reason,
        ScreenArchiveMarkGapReason::PartialEntryHour
    );
    assert_eq!(path.unknown_interval.as_ref().unwrap().start_ms, ASIGNAL);
    assert_eq!(
        path.unknown_interval.as_ref().unwrap().end_exclusive_ms,
        ASIGNAL + HOUR
    );
    assert_eq!(path.unknown_bar_count, 1);
    assert_eq!(path.unknown_bar_ms, HOUR);
    assert_eq!(path.f1.status, ScreenArchiveMarkVariantStatus::Unobserved);
    assert!(path.f1.bar.is_none() && path.f2.bar.is_none());
    assert_eq!(path.mark_source.unwrap().record.available_at_ms, SNAPSHOT);
    let second = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert!(second.position_unresolved);
    let mut path = second.mark_path.unwrap();
    assert!(path.unknown_interval.is_none());
    assert_eq!(path.unknown_bar_count, 1);
    assert_eq!(path.unknown_bar_ms, HOUR);
    assert!(path.conditional_on_survival);
    assert!(!path.risk_path_verified && !path.confirmation_eligible);
    let source = path.mark_source.as_ref().unwrap();
    assert_eq!(source.record.available_at_ms, SNAPSHOT);
    assert_eq!(source.modeled_available_at_ms, ASIGNAL + 2 * HOUR + 150);
    assert_eq!(
        path.f1.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    let f1 = path.f1.bar.as_ref().unwrap();
    assert_eq!(f1.position.as_ref().unwrap().quantity, d("0.05"));
    assert_eq!(f1.position.as_ref().unwrap().stop, d("99.7"));
    assert!(f1.position.as_ref().unwrap().profit.is_none());
    assert_eq!(f1.liquidation, Some(ScreenLiquidation::Unknown));
    assert_eq!(f1.liquidation_touched, None);
    assert!(f1.conditional_fee_only_range.is_none());
    assert!(
        f1.paths
            .iter()
            .all(|p| p.trigger.as_ref().unwrap().reason == ScreenTriggerReason::Stop)
    );
    let f2 = path.f2.bar.as_ref().unwrap();
    assert!(f2.ambiguous);
    assert_eq!(
        f2.paths[0].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Profit
    );
    assert_eq!(
        f2.paths[1].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Stop
    );
    assert_eq!(
        f2.paths[0].cash.as_ref().unwrap().opening_fee,
        session
            .open_position()
            .unwrap()
            .sizing
            .selected
            .as_ref()
            .unwrap()
            .open_fee
    );
    assert!(f2.conditional_fee_only_range.is_none());
    path.f1.first_conditional_trigger_start_ms = None;
    path.f2.first_conditional_trigger_start_ms = None;
    let third = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
    let path = third.mark_path.unwrap();
    assert_eq!(
        path.f1.status,
        ScreenArchiveMarkVariantStatus::AfterConditionalTrigger
    );
    assert_eq!(
        path.f2.status,
        ScreenArchiveMarkVariantStatus::AfterConditionalTrigger
    );
    assert_eq!(
        path.f1.first_conditional_trigger_start_ms,
        Some(ASIGNAL + HOUR)
    );
    assert!(path.f1.bar.is_none() && path.f2.bar.is_none());
    assert!(third.position_unresolved && third.sizing.is_none());
    assert!(session.open_position().is_some());
}

#[test]
fn missing_late_minute_and_excluded_marks_do_not_become_hourly_prices() {
    use futures_lab::{
        ScreenArchiveMarkGapReason, ScreenArchiveMarkVariantStatus, create_screen_archive_positions,
    };
    for (case, reason) in [
        (
            MarkCase::MissingHour,
            ScreenArchiveMarkGapReason::MissingFromSnapshot,
        ),
        (
            MarkCase::LateHour,
            ScreenArchiveMarkGapReason::MissingFromSnapshot,
        ),
        (
            MarkCase::MinuteOnly,
            ScreenArchiveMarkGapReason::MissingFromSnapshot,
        ),
        (MarkCase::ExcludedHour, ScreenArchiveMarkGapReason::Excluded),
    ] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let (cost, spec, terms) = archive_position_inputs();
        let mut session =
            create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        observe_archive_mark(&mut session, ASIGNAL, &terms);
        let missing = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        let p = missing.mark_path.unwrap();
        assert_eq!(p.unknown_interval.unwrap().reason, reason);
        assert_eq!(p.unknown_bar_count, 2);
        assert_eq!(p.unknown_bar_ms, 2 * HOUR);
        assert!(p.mark_source.is_none());
        assert!(p.f1.bar.is_none() && p.f2.bar.is_none());
        let known = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
        let p = known.mark_path.unwrap();
        assert_eq!(p.unknown_bar_count, 2);
        assert_eq!(
            p.f1.status,
            ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
        );
        let b = p.f1.bar.unwrap();
        assert!(
            b.paths
                .iter()
                .all(|p| p.trigger.as_ref().unwrap().opening_gap)
        );
        assert_eq!(b.paths[0].trigger.as_ref().unwrap().mark_price, d("90"));
        assert!(known.position_unresolved);
    }
}

#[test]
fn mark_path_prefix_does_not_depend_on_later_archive_suffix() {
    use futures_lab::create_screen_archive_positions;
    let mut results = Vec::new();
    for case in [MarkCase::Ambiguous, MarkCase::ChangedSuffix] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let (cost, spec, terms) = archive_position_inputs();
        let mut session =
            create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
        position_warmup(&mut session, &cost, Some(&spec), &terms);
        session.resolve(ASIGNAL + 400).unwrap();
        let a = observe_archive_mark(&mut session, ASIGNAL, &terms).mark_path;
        let b = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms).mark_path;
        results.push((
            serde_json::to_vec(&(a, b)).unwrap(),
            session.header().data_sha256.clone(),
        ));
    }
    assert_eq!(results[0].0, results[1].0);
    assert_ne!(results[0].1, results[1].1);
}

#[test]
fn first_conditional_protection_triggers_are_independent_for_f1_and_f2() {
    use futures_lab::{
        ScreenArchiveMarkVariantStatus, ScreenTriggerReason, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::F2ProfitOnly);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    position_warmup(&mut session, &cost, Some(&spec), &terms);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
        .mark_path
        .unwrap();
    assert_eq!(next.f1.status, ScreenArchiveMarkVariantStatus::NoTrigger);
    assert_eq!(
        next.f2.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    assert!(
        next.f2
            .bar
            .unwrap()
            .paths
            .iter()
            .all(|p| p.trigger.as_ref().unwrap().reason == ScreenTriggerReason::Profit)
    );
    let later = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms)
        .mark_path
        .unwrap();
    assert_eq!(
        later.f1.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    assert_eq!(
        later.f2.status,
        ScreenArchiveMarkVariantStatus::AfterConditionalTrigger
    );
    assert_eq!(
        later.f1.first_conditional_trigger_start_ms,
        Some(ASIGNAL + 2 * HOUR)
    );
    assert_eq!(
        later.f2.first_conditional_trigger_start_ms,
        Some(ASIGNAL + HOUR)
    );
    assert!(later.f2.bar.is_none());
}

#[test]
fn known_hour_without_touch_does_not_close_or_clear_unknown_prefix() {
    use futures_lab::{ScreenArchiveMarkVariantStatus, create_screen_archive_positions};
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::QuietThenGap);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    position_warmup(&mut session, &cost, Some(&spec), &terms);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
        .mark_path
        .unwrap();
    assert_eq!(next.f1.status, ScreenArchiveMarkVariantStatus::NoTrigger);
    assert_eq!(next.f2.status, ScreenArchiveMarkVariantStatus::NoTrigger);
    assert!(next.f1.bar.unwrap().paths.iter().all(|p| p.cash.is_none()));
    assert_eq!(next.unknown_bar_count, 1);
    let later = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms)
        .mark_path
        .unwrap();
    assert_eq!(
        later.f1.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    let cash = later.f1.bar.unwrap().paths[0].cash.clone().unwrap();
    assert_eq!(cash.proxy_exit_price, d("89.95"));
    assert_eq!(later.unknown_bar_count, 1);
    assert!(!later.risk_path_verified);
}

#[test]
fn short_mark_intrabar_paths_reverse_profit_and_stop_order() {
    use futures_lab::{ScreenTriggerReason, create_screen_archive_positions};
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Short, MarkCase::Ambiguous);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
        .mark_path
        .unwrap();
    let bar = row.f2.bar.unwrap();
    assert!(bar.ambiguous);
    assert_eq!(
        bar.paths[0].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Stop
    );
    assert_eq!(
        bar.paths[1].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Profit
    );
    assert!(
        row.f1
            .bar
            .unwrap()
            .paths
            .iter()
            .all(|p| p.trigger.as_ref().unwrap().reason == ScreenTriggerReason::Stop)
    );
}

#[test]
fn mark_accompaniment_does_not_need_contract_candle_or_new_entry_costs() {
    use futures_lab::{ScreenArchiveMarkVariantStatus, create_screen_archive_positions};
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::ContractGap);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    position_warmup(&mut session, &cost, Some(&spec), &terms);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert!(row.candidate.contract_source.is_none());
    assert!(row.candidate.row.costs.is_none());
    let path = row.mark_path.unwrap();
    assert!(path.unknown_interval.is_none());
    assert_eq!(
        path.f1.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    assert_eq!(path.f1.bar.unwrap().costs.unwrap(), cost);
}

#[test]
fn full_hour_crossing_holding_deadline_cannot_price_a_frozen_horizon_exit() {
    use futures_lab::{
        ScreenArchiveMarkGapReason, ScreenArchiveMarkVariantStatus, create_screen_archive_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::HoldingBoundary);
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_positions(&data, config, scenario, account("100")).unwrap();
    position_warmup(&mut session, &cost, Some(&spec), &terms);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    for i in 1..168 {
        let p = observe_archive_mark(&mut session, ASIGNAL + i * HOUR, &terms)
            .mark_path
            .unwrap();
        assert_eq!(p.f1.status, ScreenArchiveMarkVariantStatus::NoTrigger);
        assert!(p.unknown_interval.is_none());
    }
    let p = observe_archive_mark(&mut session, ASIGNAL + 168 * HOUR, &terms)
        .mark_path
        .unwrap();
    assert_eq!(
        p.unknown_interval.unwrap().reason,
        ScreenArchiveMarkGapReason::HoldingBoundaryUnmodeled
    );
    assert!(p.f1.bar.is_none() && p.f2.bar.is_none());
    assert_eq!(p.unknown_bar_count, 2);
    assert!(session.open_position().is_some());
}

#[test]
fn registered_minute_paths_preserve_hourly_candidates_and_unknown_minutes() {
    use futures_lab::{
        CandleInterval, ScreenArchiveMarkGapReason, ScreenArchiveMarkVariantStatus,
        ScreenArchiveMinuteClock, create_screen_archive_minute_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Minutes);
    let (cost, spec, terms) = archive_position_inputs();
    let clock = ScreenArchiveMinuteClock {
        scenario_id: "minute-clock".into(),
        registered_at_ms: config.run_as_of_ms,
        mark_delay_ms: 100,
    };
    let mut session = create_screen_archive_minute_positions(
        &data,
        config,
        scenario,
        account("100"),
        clock.clone(),
    )
    .unwrap();
    assert_eq!(session.header().minute_clock.as_ref(), Some(&clock));
    let entry = position_warmup(&mut session, &cost, Some(&spec), &terms);
    assert!(entry.pending);
    assert!(entry.minute_mark_paths.is_empty());
    let open = session.resolve(ASIGNAL + 400).unwrap();
    assert_eq!(open.position.unwrap().quantity, d("0.05"));
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert!(first.mark_path.is_none());
    assert_eq!(first.minute_mark_paths.len(), 60);
    let p = first.minute_mark_paths;
    assert_eq!(p[0].interval, CandleInterval::Minute);
    assert_eq!(
        p[0].unknown_interval.as_ref().unwrap().reason,
        ScreenArchiveMarkGapReason::PartialEntryMinute
    );
    assert!(p[0].f1.bar.is_none());
    assert_eq!(p[1].f1.status, ScreenArchiveMarkVariantStatus::NoTrigger);
    assert_eq!(p[1].model_as_of_ms, ASIGNAL + 120_100);
    assert_eq!(
        p[1].mark_source.as_ref().unwrap().record.available_at_ms,
        SNAPSHOT
    );
    assert_eq!(
        p[2].unknown_interval.as_ref().unwrap().reason,
        ScreenArchiveMarkGapReason::MissingFromSnapshot
    );
    assert_eq!(
        p[3].f1.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    assert!(p[3].f2.bar.as_ref().unwrap().ambiguous);
    assert_eq!(
        p[4].f1.status,
        ScreenArchiveMarkVariantStatus::AfterConditionalTrigger
    );
    assert_eq!(
        p[5].unknown_interval.as_ref().unwrap().reason,
        ScreenArchiveMarkGapReason::MissingFromSnapshot
    );
    assert_eq!(p[59].unknown_bar_count, 3);
    assert_eq!(p[59].unknown_bar_ms, 180_000);
    assert!(!p[59].confirmation_eligible);
    let second = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert_eq!(
        second.minute_mark_paths[0].expected_start_ms,
        ASIGNAL + HOUR
    );
    assert!(second.position_unresolved);
}

#[test]
fn minute_mode_registration_is_explicit_and_no_hourly_fallback() {
    use futures_lab::{
        ScreenArchiveMarkGapReason, ScreenArchiveMinuteClock,
        create_screen_archive_minute_positions, create_screen_archive_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Ambiguous);
    let clock = ScreenArchiveMinuteClock {
        scenario_id: "minute-tests".into(),
        registered_at_ms: config.run_as_of_ms,
        mark_delay_ms: config.clock.decision_delay_ms,
    };
    for bad in [
        ScreenArchiveMinuteClock {
            registered_at_ms: config.run_as_of_ms + 1,
            ..clock.clone()
        },
        ScreenArchiveMinuteClock {
            mark_delay_ms: config.clock.decision_delay_ms + 1,
            ..clock.clone()
        },
        ScreenArchiveMinuteClock {
            scenario_id: "".into(),
            ..clock.clone()
        },
    ] {
        assert!(
            create_screen_archive_minute_positions(
                &data,
                config.clone(),
                scenario.clone(),
                account("100"),
                bad
            )
            .is_err()
        );
    }
    let (cost, spec, terms) = archive_position_inputs();
    let mut hour =
        create_screen_archive_positions(&data, config.clone(), scenario.clone(), account("100"))
            .unwrap();
    let mut minute =
        create_screen_archive_minute_positions(&data, config, scenario, account("100"), clock)
            .unwrap();
    let h = position_warmup(&mut hour, &cost, Some(&spec), &terms);
    let m = position_warmup(&mut minute, &cost, Some(&spec), &terms);
    assert_eq!(h.candidate, m.candidate);
    assert_eq!(
        serde_json::to_value(h.sizing).unwrap(),
        serde_json::to_value(m.sizing).unwrap()
    );
    assert_eq!(
        hour.resolve(ASIGNAL + 400).unwrap().position,
        minute.resolve(ASIGNAL + 400).unwrap().position
    );
    for s in [ASIGNAL, ASIGNAL + HOUR] {
        let h = observe_archive_mark(&mut hour, s, &terms);
        let m = observe_archive_mark(&mut minute, s, &terms);
        assert!(h.mark_path.is_some());
        assert!(m.mark_path.is_none());
        assert!(
            m.minute_mark_paths
                .iter()
                .all(|p| p.unknown_interval.is_some() && p.f1.bar.is_none())
        );
        assert_eq!(
            m.minute_mark_paths
                .last()
                .unwrap()
                .unknown_interval
                .as_ref()
                .unwrap()
                .reason,
            ScreenArchiveMarkGapReason::MissingFromSnapshot
        );
    }
}

#[test]
fn minute_prefix_ignores_changed_suffix_and_exclusions_are_per_minute() {
    use futures_lab::{
        ScreenArchiveMarkGapReason, ScreenArchiveMinuteClock,
        create_screen_archive_minute_positions,
    };
    let mut prefixes = Vec::new();
    for case in [
        MarkCase::Minutes,
        MarkCase::MinutesSuffix,
        MarkCase::MinutesExcluded,
    ] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let clock = ScreenArchiveMinuteClock {
            scenario_id: "minute-clock".into(),
            registered_at_ms: config.run_as_of_ms,
            mark_delay_ms: 100,
        };
        let (cost, spec, terms) = archive_position_inputs();
        let mut session =
            create_screen_archive_minute_positions(&data, config, scenario, account("100"), clock)
                .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        prefixes.push(
            serde_json::to_vec(
                &observe_archive_mark(&mut session, ASIGNAL, &terms).minute_mark_paths,
            )
            .unwrap(),
        );
        let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        if matches!(case, MarkCase::MinutesExcluded) {
            assert!(next.candidate.mark_source.is_none());
            assert!(next.minute_mark_paths[4].mark_source.is_some());
            assert_eq!(
                next.minute_mark_paths[5]
                    .unknown_interval
                    .as_ref()
                    .unwrap()
                    .reason,
                ScreenArchiveMarkGapReason::Excluded
            );
            assert!(next.minute_mark_paths[6].mark_source.is_some());
        }
    }
    assert_eq!(prefixes[0], prefixes[1]);
    assert_eq!(prefixes[0], prefixes[2]);
}

#[test]
fn conflicting_minute_receipts_latch_failure_without_closing_position() {
    use futures_lab::{
        ScreenArchiveMinuteClock, ScreenArchivePositionInput,
        create_screen_archive_minute_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::MinutesConflict);
    let clock = ScreenArchiveMinuteClock {
        scenario_id: "conflict".into(),
        registered_at_ms: config.run_as_of_ms,
        mark_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs();
    let mut session =
        create_screen_archive_minute_positions(&data, config, scenario, account("100"), clock)
            .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let open = session.resolve(ASIGNAL + 400).unwrap().position;
    for start in [ASIGNAL, ASIGNAL + HOUR] {
        assert!(
            session
                .observe(ScreenArchivePositionInput {
                    expected_start_ms: start,
                    costs: None,
                    spec: None,
                    terms: &terms
                })
                .is_err()
        );
        assert_eq!(session.open_position().unwrap().position, open);
    }
}

#[test]
fn archive_funding_uses_settled_rate_and_two_mark_windows_without_double_debit() {
    use futures_lab::{
        ScreenArchiveFundingClock, ScreenArchiveFundingExposure,
        create_screen_archive_funding_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Funding);
    let clock = ScreenArchiveFundingClock {
        scenario_id: "historical-settlement".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        clock.clone(),
    )
    .unwrap();
    assert_eq!(session.header().funding_clock.as_ref(), Some(&clock));
    let candidate = position_warmup(&mut session, &cost, Some(&spec), &terms);
    assert!(candidate.funding.is_empty());
    let saved = candidate.sizing.unwrap().funding.unwrap();
    assert_eq!(saved.settlement_times_ms[0], ASIGNAL);
    assert_eq!(saved.settlement_times_ms.len(), saved.settlement_count);
    let open = session.resolve(ASIGNAL + 400).unwrap();
    let q = open.position.as_ref().unwrap().quantity;
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert_eq!(first.funding.len(), 1);
    let f = &first.funding[0];
    assert_eq!(f.settlement_ms, ASIGNAL);
    assert_eq!(f.settled_rate, Some(d("0.001")));
    assert_eq!(
        f.rate_source.as_ref().unwrap().record.available_at_ms,
        SNAPSHOT
    );
    assert_eq!(
        f.rate_source.as_ref().unwrap().modeled_available_at_ms,
        ASIGNAL + 100
    );
    assert_eq!(
        f.f1.exposure,
        ScreenArchiveFundingExposure::BoundaryInclusionUnknown
    );
    let range = f.f1.conditional_cash_range.as_ref().unwrap();
    assert_eq!(range.minimum, -q * d("115") * d("0.001"));
    assert_eq!(range.maximum, d("0"));
    assert_eq!(f.mark_bars.len(), 2);
    assert!(!f.money_applied);
    assert!(!f.confirmation_eligible);
    let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert_eq!(next.funding.len(), 1);
    assert_eq!(next.funding[0].settlement_ms, ASIGNAL + HOUR);
    assert_eq!(
        next.funding[0].f1.exposure,
        ScreenArchiveFundingExposure::ConditionalFull
    );
    assert!(
        next.funding[0]
            .f1
            .conditional_cash_range
            .as_ref()
            .unwrap()
            .maximum
            < d("0")
    );
    assert!(next.position_unresolved);
    assert_eq!(session.open_position().unwrap().position, open.position);
}

#[test]
fn funding_late_rate_or_missing_mark_never_becomes_zero_or_uses_forecast() {
    use futures_lab::{
        ScreenArchiveFundingClock, ScreenArchiveUnknown, create_screen_archive_funding_positions,
    };
    for case in [MarkCase::FundingLate, MarkCase::FundingMissingMark] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let clock = ScreenArchiveFundingClock {
            scenario_id: "unknown".into(),
            registered_at_ms: config.run_as_of_ms,
            rate_delay_ms: 100,
        };
        let (cost, spec, terms) = archive_position_inputs_with_interval(60);
        let mut session = create_screen_archive_funding_positions(
            &data,
            config,
            scenario,
            account("100"),
            None,
            clock,
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        observe_archive_mark(&mut session, ASIGNAL, &terms);
        let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        let funding = &row.funding[0];
        if matches!(case, MarkCase::FundingLate) {
            assert_eq!(
                funding.rate_unknown,
                Some(ScreenArchiveUnknown::MissingFromSnapshot)
            );
            assert!(funding.settled_rate.is_none());
            assert!(funding.mark_minimum.is_some());
        } else {
            assert_eq!(funding.settled_rate, Some(d("0.001")));
            assert!(funding.mark_minimum.is_none());
            assert!(funding.mark_maximum.is_none());
            assert!(funding.mark_bars[1].source.is_none());
        }
        assert!(funding.f1.conditional_cash_range.is_none());
        assert!(funding.f2.conditional_cash_range.is_none());
    }
}

#[test]
fn funding_negative_rate_reverses_long_and_short_cash_ranges() {
    use futures_lab::{ScreenArchiveFundingClock, create_screen_archive_funding_positions};
    for side in [PositionSide::Long, PositionSide::Short] {
        let (data, config, scenario) = archive_mark_fixture(side, MarkCase::FundingNegative);
        let clock = ScreenArchiveFundingClock {
            scenario_id: "negative".into(),
            registered_at_ms: config.run_as_of_ms,
            rate_delay_ms: 100,
        };
        let (cost, spec, terms) = archive_position_inputs_with_interval(60);
        let mut session = create_screen_archive_funding_positions(
            &data,
            config,
            scenario,
            account("100"),
            None,
            clock,
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        let row = observe_archive_mark(&mut session, ASIGNAL, &terms);
        let r = row.funding[0].f1.conditional_cash_range.as_ref().unwrap();
        if side == PositionSide::Long {
            assert_eq!(r.minimum, d("0"));
            assert!(r.maximum > d("0"));
        } else {
            assert!(r.minimum < d("0"));
            assert_eq!(r.maximum, d("0"));
        }
    }
}

#[test]
fn funding_clock_delays_rows_and_future_rate_does_not_change_prefix() {
    use futures_lab::{ScreenArchiveFundingClock, create_screen_archive_funding_positions};
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FundingDelayed);
    let clock = ScreenArchiveFundingClock {
        scenario_id: "delay".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: HOUR,
    };
    assert!(
        create_screen_archive_funding_positions(
            &data,
            config.clone(),
            scenario.clone(),
            account("100"),
            None,
            ScreenArchiveFundingClock {
                rate_delay_ms: HOUR + 1,
                ..clock.clone()
            }
        )
        .is_err()
    );
    let (cost, spec, terms) = archive_position_inputs_with_interval(30);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        clock,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert_eq!(first.funding.len(), 1);
    assert_eq!(first.next_funding_settlement_ms, Some(ASIGNAL + HOUR / 2));
    let second = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert_eq!(
        second
            .funding
            .iter()
            .map(|r| r.settlement_ms)
            .collect::<Vec<_>>(),
        vec![ASIGNAL + HOUR / 2, ASIGNAL + HOUR]
    );
    let mut prefixes = Vec::new();
    for case in [MarkCase::Funding, MarkCase::FundingFutureRate] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let clock = ScreenArchiveFundingClock {
            scenario_id: "prefix".into(),
            registered_at_ms: config.run_as_of_ms,
            rate_delay_ms: 100,
        };
        let (cost, spec, terms) = archive_position_inputs_with_interval(60);
        let mut session = create_screen_archive_funding_positions(
            &data,
            config,
            scenario,
            account("100"),
            None,
            clock,
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
        let second = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        prefixes.push(serde_json::to_vec(&(first.funding, second.funding)).unwrap());
    }
    assert_eq!(prefixes[0], prefixes[1]);
}

#[test]
fn funding_conflicting_settled_receipts_fail_closed_and_preserve_open() {
    use futures_lab::{
        ScreenArchiveFundingClock, ScreenArchivePositionInput,
        create_screen_archive_funding_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FundingConflict);
    let clock = ScreenArchiveFundingClock {
        scenario_id: "conflict".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        clock,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let open = session.resolve(ASIGNAL + 400).unwrap().position;
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    for start in [ASIGNAL + HOUR, ASIGNAL + 2 * HOUR] {
        assert!(
            session
                .observe(ScreenArchivePositionInput {
                    expected_start_ms: start,
                    costs: None,
                    spec: None,
                    terms: &terms
                })
                .is_err()
        );
        assert_eq!(session.open_position().unwrap().position, open);
    }
}

#[test]
fn funding_minute_uses_minute_bounds_and_never_resurrects_prior_trigger() {
    use futures_lab::{
        CandleInterval, ScreenArchiveFundingClock, ScreenArchiveFundingExposure,
        ScreenArchiveMinuteClock, create_screen_archive_funding_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FundingMinute);
    let clock = ScreenArchiveFundingClock {
        scenario_id: "minute-funding".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: 100,
    };
    let minute = ScreenArchiveMinuteClock {
        scenario_id: "minute-mark".into(),
        registered_at_ms: config.run_as_of_ms,
        mark_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        Some(minute),
        clock,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert_eq!(first.funding[0].interval, CandleInterval::Minute);
    assert_eq!(first.funding[0].mark_bars[0].start_ms, ASIGNAL - 60_000);
    assert_eq!(first.funding[0].mark_bars[1].start_ms, ASIGNAL);
    assert!(first.funding[0].f1.conditional_cash_range.is_some());
    let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    assert_eq!(
        next.funding[0].f1.exposure,
        ScreenArchiveFundingExposure::EarlierConditionalTriggerUnresolved
    );
    assert!(next.funding[0].f1.conditional_cash_range.is_none());
    assert!(next.position_unresolved);
}

#[test]
fn actual_unscheduled_settlement_is_flagged_once_not_silently_added_to_expected_cash() {
    use futures_lab::{ScreenArchiveFundingClock, create_screen_archive_funding_positions};
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FundingDelayed);
    let clock = ScreenArchiveFundingClock {
        scenario_id: "unexpected".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        clock,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert_eq!(first.funding.len(), 1);
    assert_eq!(first.unexpected_funding.len(), 1);
    assert_eq!(
        first.unexpected_funding[0].settlement_ms,
        ASIGNAL + HOUR / 2
    );
    assert_eq!(first.unexpected_funding[0].settled_rate, d("0.001"));
    assert!(!first.unexpected_funding[0].confirmation_eligible);
    assert!(!first.funding[0].schedule_verified);
    assert!(
        observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
            .unexpected_funding
            .is_empty()
    );
}

#[test]
fn archive_channel_exit_is_delayed_priced_proxy_and_prevents_repeated_mark_exit() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveExitStatus, ScreenArchiveMarkVariantStatus,
        create_screen_archive_exit_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Channel);
    let exit = ScreenArchiveExitScenario {
        source_ref: "close-proxy".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
    };
    let (cost, spec, terms) = archive_position_inputs();
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        None,
        exit.clone(),
    )
    .unwrap();
    assert_eq!(session.header().exit_scenario.as_ref(), Some(&exit));
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let open = session.resolve(ASIGNAL + 400).unwrap().position.unwrap();
    let first = observe_archive_mark(&mut session, ASIGNAL, &terms);
    assert_eq!(
        first.exit.as_ref().unwrap().f1.status,
        ScreenArchiveExitStatus::NoConditionalExit
    );
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let report = row.exit.unwrap();
    assert!(report.channel_crossed.unwrap());
    let f = report.f1;
    assert_eq!(f.status, ScreenArchiveExitStatus::FirstConditionalExit);
    let action = f.action.unwrap();
    assert_eq!(action.window.reason, ScreenArchiveExitReason::Channel);
    assert_eq!(action.window.start_ms, ASIGNAL + 2 * HOUR + 150);
    assert_eq!(action.earliest_proxy_fill_ms, ASIGNAL + 2 * HOUR + 400);
    assert_eq!(action.reference_price, Some(d("98")));
    let cash = action.cash.unwrap();
    assert_eq!(cash.proxy_exit_price, d("97.95"));
    assert_eq!(
        cash.gross_pnl,
        open.quantity * (d("97.95") - open.entry_price)
    );
    assert!(!report.execution_verified);
    assert!(row.position_unresolved);
    let after = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
    assert_eq!(
        after.mark_path.unwrap().f1.status,
        ScreenArchiveMarkVariantStatus::AfterConditionalTrigger
    );
    assert!(after.exit.unwrap().f1.action.is_none());
    assert_eq!(
        session.open_position().unwrap().position.as_ref(),
        Some(&open)
    );
}

#[test]
fn channel_is_strict_and_gap_resets_exit_window_and_short_reverses_cash() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitScenario, ScreenArchiveExitStatus,
        create_screen_archive_exit_positions,
    };
    for (side, case) in [
        (PositionSide::Long, MarkCase::ChannelEquality),
        (PositionSide::Long, MarkCase::ChannelGap),
        (PositionSide::Short, MarkCase::Channel),
    ] {
        let (data, config, scenario) = archive_mark_fixture(side, case);
        let exit = ScreenArchiveExitScenario {
            source_ref: "close-proxy".into(),
            registered_at_ms: config.run_as_of_ms,
            price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
        };
        let (cost, spec, terms) = archive_position_inputs();
        let mut session = create_screen_archive_exit_positions(
            &data,
            config,
            scenario,
            account("100"),
            None,
            None,
            exit,
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        let open = session.resolve(ASIGNAL + 400).unwrap().position.unwrap();
        observe_archive_mark(&mut session, ASIGNAL, &terms);
        let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
            .exit
            .unwrap();
        match case {
            MarkCase::ChannelEquality => {
                assert_eq!(row.channel_crossed, Some(false));
                assert_eq!(row.f1.status, ScreenArchiveExitStatus::NoConditionalExit);
            }
            MarkCase::ChannelGap => {
                assert!(row.channel_crossed.is_none());
                let next = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms)
                    .exit
                    .unwrap();
                assert!(next.channel_crossed.is_none());
                assert!(next.channel.unwrap().previous_low.is_none());
                assert!(next.f1.action.is_none());
            }
            _ => {
                assert_eq!(row.channel_crossed, Some(true));
                let cash = row.f1.action.unwrap().cash.unwrap();
                assert_eq!(cash.proxy_exit_price, d("108.06"));
                assert_eq!(
                    cash.gross_pnl,
                    open.quantity * (open.entry_price - d("108.06"))
                );
            }
        }
    }
}

#[test]
fn conditional_mark_profit_has_priority_for_f2_while_f1_can_exit_channel() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveExitStatus, ScreenArchiveMarkVariantStatus,
        create_screen_archive_exit_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::ChannelF2Prior);
    let exit = ScreenArchiveExitScenario {
        source_ref: "close-proxy".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
    };
    let (cost, spec, terms) = archive_position_inputs();
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        None,
        exit,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let outcome = row.outcome.as_ref().unwrap();
    assert_eq!(outcome.f1.paths.len(), 1);
    assert_eq!(outcome.f2.paths.len(), 2);
    assert_ne!(
        outcome.f2.paths[0].path_order,
        outcome.f2.paths[1].path_order
    );
    assert!(outcome.f2.funding_clock_missing);
    assert!(outcome.f2.paths.iter().all(|p| p.conditional_pnl.is_none()));
    let mark = row.mark_path.unwrap();
    assert_eq!(mark.f1.status, ScreenArchiveMarkVariantStatus::NoTrigger);
    assert_eq!(
        mark.f2.status,
        ScreenArchiveMarkVariantStatus::FirstConditionalTrigger
    );
    let exit = row.exit.unwrap();
    assert_eq!(
        exit.f1.action.unwrap().window.reason,
        ScreenArchiveExitReason::Channel
    );
    assert_eq!(
        exit.f2.status,
        ScreenArchiveExitStatus::PriorConditionalExit
    );
    assert_eq!(
        exit.f2.first_trigger.unwrap().reason,
        ScreenArchiveExitReason::MarkPath
    );
    assert!(exit.f2.action.is_none());
}

#[test]
fn holding_timer_is_prior_to_later_channel_and_only_uses_known_pre_timer_reference() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveMarkGapReason, create_screen_archive_exit_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::ChannelHolding);
    let exit = ScreenArchiveExitScenario {
        source_ref: "timer".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
    };
    let (cost, spec, terms) = archive_position_inputs();
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        None,
        exit,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    for i in 21..189 {
        let row = observe_archive_mark(&mut session, ABASE + i * HOUR, &terms);
        assert!(row.exit.unwrap().f1.action.is_none());
    }
    let row = observe_archive_mark(&mut session, ABASE + 189 * HOUR, &terms);
    assert_eq!(
        row.mark_path.unwrap().unknown_interval.unwrap().reason,
        ScreenArchiveMarkGapReason::HoldingBoundaryUnmodeled
    );
    let exit = row.exit.unwrap();
    assert!(exit.holding_due);
    assert_eq!(exit.channel_crossed, Some(true));
    let a = exit.f1.action.unwrap();
    assert_eq!(a.window.reason, ScreenArchiveExitReason::Holding);
    assert_eq!(a.window.start_ms, ASIGNAL + 168 * HOUR + 400);
    assert_eq!(a.earliest_proxy_fill_ms, ASIGNAL + 168 * HOUR + 650);
    assert!(a.unpriced.is_none());
    assert_eq!(a.reference_price, Some(d("100")));
    assert_eq!(a.cash.as_ref().unwrap().proxy_exit_price, d("99.95"));
    assert_eq!(
        a.reference_source.as_ref().unwrap().record.effective_at_ms,
        ASIGNAL + 168 * HOUR
    );
    assert!(a.reference_source.as_ref().unwrap().modeled_available_at_ms < a.window.start_ms);
    assert!(
        observe_archive_mark(&mut session, ABASE + 190 * HOUR, &terms)
            .exit
            .unwrap()
            .f1
            .action
            .is_none()
    );
}

#[test]
fn funding_boundary_uses_timed_exit_window_not_full_hour_and_no_second_exit() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveFundingClock, ScreenArchiveFundingExposure,
        create_screen_archive_exit_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::ChannelFunding);
    let exit = ScreenArchiveExitScenario {
        source_ref: "close-proxy".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
    };
    let funding = ScreenArchiveFundingClock {
        scenario_id: "settled".into(),
        registered_at_ms: config.run_as_of_ms,
        rate_delay_ms: 100,
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        Some(funding),
        exit,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let outcome = row.outcome.as_ref().unwrap();
    let first = &outcome.f1;
    assert_eq!(first.paths.len(), 1);
    assert!(first.funding_pending);
    assert!(first.paths[0].conditional_pnl.is_none());
    let first_cash = first.paths[0].fee_only_cash.clone().unwrap();
    let prior = first.known_funding;
    let window = row.exit.unwrap().f1.action.unwrap().window;
    assert_eq!(window.reason, ScreenArchiveExitReason::Channel);
    assert_eq!(
        row.funding[0].f1.exposure,
        ScreenArchiveFundingExposure::ConditionalFull
    );
    let next = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
    let f = &next.funding[0].f1;
    assert_eq!(f.first_trigger_window, Some(window));
    assert_eq!(
        f.exposure,
        ScreenArchiveFundingExposure::BoundaryInclusionUnknown
    );
    assert_eq!(f.conditional_cash_range.as_ref().unwrap().maximum, d("0"));
    let aggregate = next.outcome.as_ref().unwrap();
    let lane = &aggregate.f1;
    assert_eq!(lane.first_trigger, Some(window));
    assert!(!lane.funding_pending);
    assert_eq!(lane.paths[0].fee_only_cash.as_ref(), Some(&first_cash));
    let range = f.conditional_cash_range.as_ref().unwrap();
    assert_eq!(lane.known_funding.minimum, prior.minimum + range.minimum);
    assert_eq!(lane.known_funding.maximum, prior.maximum + range.maximum);
    let total = lane.paths[0].conditional_pnl.unwrap();
    assert_eq!(
        total.minimum,
        first_cash.pnl_after_fees_before_funding + lane.known_funding.minimum
    );
    assert_eq!(
        total.maximum,
        first_cash.pnl_after_fees_before_funding + lane.known_funding.maximum
    );
    assert!(!aggregate.confirmation_eligible);
    assert!(aggregate.position_unresolved);
    assert!(next.exit.unwrap().f1.action.is_none());
    assert!(next.position_unresolved);
}

#[test]
fn exit_scenario_requires_registration_and_can_intentionally_leave_channel_unpriced() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitScenario, ScreenArchiveExitUnpriced,
        create_screen_archive_exit_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Channel);
    let exit = ScreenArchiveExitScenario {
        source_ref: "unpriced".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::Unpriced,
    };
    assert!(
        create_screen_archive_exit_positions(
            &data,
            config.clone(),
            scenario.clone(),
            account("100"),
            None,
            None,
            ScreenArchiveExitScenario {
                registered_at_ms: config.run_as_of_ms + 1,
                ..exit.clone()
            }
        )
        .is_err()
    );
    let (cost, spec, terms) = archive_position_inputs();
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        None,
        exit,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let a = row.exit.unwrap().f1.action.unwrap();
    assert_eq!(
        a.unpriced,
        Some(ScreenArchiveExitUnpriced::ScenarioUnpriced)
    );
    assert!(a.cash.is_none());
}

#[test]
fn holding_without_known_pre_timer_reference_does_not_use_later_close() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitScenario, ScreenArchiveExitUnpriced,
        create_screen_archive_exit_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::ChannelHoldingMissing);
    let exit = ScreenArchiveExitScenario {
        source_ref: "timer-missing".into(),
        registered_at_ms: config.run_as_of_ms,
        price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
    };
    let (cost, spec, terms) = archive_position_inputs();
    let mut session = create_screen_archive_exit_positions(
        &data,
        config,
        scenario,
        account("100"),
        None,
        None,
        exit,
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    for i in 21..189 {
        observe_archive_mark(&mut session, ABASE + i * HOUR, &terms);
    }
    let row = observe_archive_mark(&mut session, ABASE + 189 * HOUR, &terms);
    assert!(row.candidate.contract_source.is_some());
    let a = row.exit.unwrap().f1.action.unwrap();
    assert_eq!(
        a.unpriced,
        Some(ScreenArchiveExitUnpriced::TimerPriceUnknown)
    );
    assert!(a.cash.is_none());
    assert!(a.reference_source.is_none());
}

#[test]
fn financial_limits_use_matured_funding_once_and_preempt_channel() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveFinanceUnknown, ScreenArchiveFinancialLimitStatus, ScreenArchiveFinancialMode,
        ScreenArchiveFinancialScenario, ScreenArchiveFundingClock,
        create_screen_archive_financial_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Financial);
    let at = config.run_as_of_ms;
    let mode = ScreenArchiveFinancialMode {
        minute_clock: None,
        funding_clock: ScreenArchiveFundingClock {
            scenario_id: "historical".into(),
            registered_at_ms: at,
            rate_delay_ms: 100,
        },
        exit_scenario: ScreenArchiveExitScenario {
            source_ref: "close-proxy".into(),
            registered_at_ms: at,
            price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
        },
        financial_scenario: ScreenArchiveFinancialScenario {
            source_ref: "limits".into(),
            registered_at_ms: at,
            week_anchor_ms: ABASE,
        },
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(120);
    let mut session =
        create_screen_archive_financial_positions(&data, config, scenario, account("100"), mode)
            .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let open = session.resolve(ASIGNAL + 400).unwrap();
    let a = observe_archive_mark(&mut session, ASIGNAL, &terms);
    let f = a.financial.unwrap();
    assert_eq!(
        f.f1.unknown,
        Some(ScreenArchiveFinanceUnknown::FundingPending)
    );
    assert!(f.f1.valuation.is_none());
    assert!(f.f1.action.is_none());
    let b = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let f = b.financial.unwrap();
    let v = f.f1.valuation.as_ref().unwrap();
    let expected = &b.funding[0].f1.conditional_cash_range.as_ref().unwrap();
    assert_eq!(v.funding.minimum, expected.minimum);
    assert_eq!(v.funding.maximum, expected.maximum);
    assert_eq!(
        v.opening_fee,
        open.sizing.selected.as_ref().unwrap().open_fee
    );
    assert_eq!(
        v.equity.minimum,
        d("100") + v.gross_pnl - v.opening_fee - v.closing_fee + expected.minimum
    );
    assert_eq!(
        f.f1.daily.status,
        ScreenArchiveFinancialLimitStatus::AllOutcomesBreach
    );
    assert!(f.f1.daily.latched);
    assert!(f.f1.unknown_valuation_seen);
    assert_eq!(
        f.f1.action.as_ref().unwrap().window.reason,
        ScreenArchiveExitReason::Financial
    );
    assert!(b.exit.unwrap().f1.action.is_none());
    assert!(b.position_unresolved);
    let c = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
    let f = c.financial.unwrap();
    assert!(f.f1.action.is_none());
    assert!(f.f1.daily.latched);
    assert!(!f.confirmation_eligible);
}

#[test]
fn unknown_funding_and_small_funding_do_not_invent_financial_exit_or_block_known_channel() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveFinanceUnknown, ScreenArchiveFinancialLimitStatus, ScreenArchiveFinancialMode,
        ScreenArchiveFinancialScenario, ScreenArchiveFundingClock,
        create_screen_archive_financial_positions,
    };
    for case in [MarkCase::FinancialLate, MarkCase::FinancialSmall] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let at = config.run_as_of_ms;
        let mode = ScreenArchiveFinancialMode {
            minute_clock: None,
            funding_clock: ScreenArchiveFundingClock {
                scenario_id: "historical".into(),
                registered_at_ms: at,
                rate_delay_ms: 100,
            },
            exit_scenario: ScreenArchiveExitScenario {
                source_ref: "close-proxy".into(),
                registered_at_ms: at,
                price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
            },
            financial_scenario: ScreenArchiveFinancialScenario {
                source_ref: "limits".into(),
                registered_at_ms: at,
                week_anchor_ms: ABASE,
            },
        };
        let (cost, spec, terms) = archive_position_inputs_with_interval(120);
        let mut session = create_screen_archive_financial_positions(
            &data,
            config,
            scenario,
            account("100"),
            mode,
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        observe_archive_mark(&mut session, ASIGNAL, &terms);
        let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        let f = row.financial.unwrap();
        if matches!(case, MarkCase::FinancialLate) {
            assert_eq!(
                f.f1.unknown,
                Some(ScreenArchiveFinanceUnknown::FundingUnresolved)
            );
            assert!(f.f1.valuation.is_none());
            assert!(f.f1.funding_accumulated.is_none());
        } else {
            assert!(f.f1.valuation.is_some());
            assert_eq!(f.f1.daily.status, ScreenArchiveFinancialLimitStatus::Below);
        }
        assert!(f.f1.action.is_none());
        assert_eq!(
            row.exit.unwrap().f1.action.unwrap().window.reason,
            ScreenArchiveExitReason::Channel
        );
    }
}

#[test]
fn sampled_finance_accumulates_settlements_once_and_does_not_reset_day_after_gap() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitScenario, ScreenArchiveFinanceUnknown,
        ScreenArchiveFinancialLimitStatus, ScreenArchiveFinancialMode,
        ScreenArchiveFinancialScenario, ScreenArchiveFundingClock,
        create_screen_archive_financial_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FinancialQuiet);
    let at = config.run_as_of_ms;
    let mode = ScreenArchiveFinancialMode {
        minute_clock: None,
        funding_clock: ScreenArchiveFundingClock {
            scenario_id: "historical".into(),
            registered_at_ms: at,
            rate_delay_ms: 100,
        },
        exit_scenario: ScreenArchiveExitScenario {
            source_ref: "close-proxy".into(),
            registered_at_ms: at,
            price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
        },
        financial_scenario: ScreenArchiveFinancialScenario {
            source_ref: "limits".into(),
            registered_at_ms: at,
            week_anchor_ms: ABASE,
        },
    };
    let (cost, spec, terms) = archive_position_inputs_with_interval(120);
    assert!(
        create_screen_archive_financial_positions(
            &data,
            config.clone(),
            scenario.clone(),
            account("100"),
            ScreenArchiveFinancialMode {
                financial_scenario: ScreenArchiveFinancialScenario {
                    week_anchor_ms: ABASE + HOUR,
                    ..mode.financial_scenario.clone()
                },
                ..mode.clone()
            }
        )
        .is_err()
    );
    let mut session =
        create_screen_archive_financial_positions(&data, config, scenario, account("100"), mode)
            .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let first = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let f = first.financial.unwrap();
    let first_cash = f.f1.funding_accumulated.unwrap();
    let peak = f.f1.sampled_peak;
    assert!(f.f1.valuation.is_some());
    let midnight = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
    let f = midnight.financial.unwrap();
    assert_eq!(f.day_start_ms, ABASE + 24 * HOUR);
    assert_eq!(
        f.f1.unknown,
        Some(ScreenArchiveFinanceUnknown::FundingPending)
    );
    assert!(f.f1.daily.baseline.is_none());
    assert_eq!(f.f1.sampled_peak, peak);
    let next = observe_archive_mark(&mut session, ASIGNAL + 3 * HOUR, &terms);
    let cash = next.funding[0].f1.conditional_cash_range.as_ref().unwrap();
    let f = next.financial.unwrap();
    let cumulative = f.f1.funding_accumulated.unwrap();
    assert_eq!(cumulative.minimum, first_cash.minimum + cash.minimum);
    assert_eq!(cumulative.maximum, first_cash.maximum + cash.maximum);
    assert!(f.f1.valuation.is_some());
    assert!(f.f1.daily.baseline.is_none());
    assert_eq!(
        f.f1.daily.status,
        ScreenArchiveFinancialLimitStatus::Unknown
    );
    assert!(f.f1.sampled_peak.maximum >= peak.maximum);
    assert!(f.f1.unknown_valuation_seen);
}

#[test]
fn first_conditional_outcome_keeps_alternative_mark_cash_separate_and_excludes_later_funding() {
    use futures_lab::{
        ScreenArchiveFundingClock, ScreenArchiveMinuteClock, ScreenTriggerReason,
        create_screen_archive_funding_positions,
    };
    let (data, config, scenario) =
        archive_mark_fixture(PositionSide::Long, MarkCase::FundingMinute);
    let at = config.run_as_of_ms;
    let (cost, spec, terms) = archive_position_inputs_with_interval(60);
    let mut session = create_screen_archive_funding_positions(
        &data,
        config,
        scenario,
        account("100"),
        Some(ScreenArchiveMinuteClock {
            scenario_id: "minute".into(),
            registered_at_ms: at,
            mark_delay_ms: 100,
        }),
        ScreenArchiveFundingClock {
            scenario_id: "settled".into(),
            registered_at_ms: at,
            rate_delay_ms: 100,
        },
    )
    .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    let open = session.resolve(ASIGNAL + 400).unwrap();
    let row = observe_archive_mark(&mut session, ASIGNAL, &terms);
    let first = row.outcome.unwrap();
    let lane = &first.f2;
    assert_eq!(lane.paths.len(), 2);
    assert_eq!(lane.paths[0].mark_reason, Some(ScreenTriggerReason::Profit));
    assert_eq!(lane.paths[1].mark_reason, Some(ScreenTriggerReason::Stop));
    assert_eq!(lane.included_settlements, 1);
    assert_eq!(lane.unknown_settlements, 0);
    assert!(!lane.funding_pending);
    for path in &lane.paths {
        let cash = path.fee_only_cash.as_ref().unwrap();
        let range = path.conditional_pnl.unwrap();
        assert_eq!(
            cash.opening_fee,
            open.sizing.selected.as_ref().unwrap().open_fee
        );
        assert_eq!(
            range.minimum,
            cash.pnl_after_fees_before_funding + lane.known_funding.minimum
        );
        assert_eq!(
            range.maximum,
            cash.pnl_after_fees_before_funding + lane.known_funding.maximum
        );
    }
    assert!(
        lane.paths[0].conditional_pnl.unwrap().minimum
            > lane.paths[1].conditional_pnl.unwrap().maximum
    );
    let next = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms)
        .outcome
        .unwrap();
    assert_eq!(next.f2.excluded_after_trigger, 1);
    assert_eq!(next.f2.known_funding, lane.known_funding);
    assert_eq!(next.f2.paths, lane.paths);
    assert!(!next.schedule_verified);
    assert!(!next.money_applied);
    assert!(!next.confirmation_eligible);
    assert!(next.position_unresolved);
}

#[test]
fn first_conditional_outcome_never_fills_missing_rates_or_unscheduled_funding_with_zero() {
    use futures_lab::{ScreenArchiveFundingClock, create_screen_archive_funding_positions};
    for case in [MarkCase::FundingLate, MarkCase::FundingDelayed] {
        let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, case);
        let at = config.run_as_of_ms;
        let (cost, spec, terms) = archive_position_inputs_with_interval(60);
        let mut session = create_screen_archive_funding_positions(
            &data,
            config,
            scenario,
            account("100"),
            None,
            ScreenArchiveFundingClock {
                scenario_id: "settled".into(),
                registered_at_ms: at,
                rate_delay_ms: 100,
            },
        )
        .unwrap();
        assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
        session.resolve(ASIGNAL + 400).unwrap();
        observe_archive_mark(&mut session, ASIGNAL, &terms);
        observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
        let row = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms);
        let outcome = row.outcome.unwrap();
        assert!(outcome.f1.first_trigger.is_some());
        assert_eq!(outcome.f1.paths.len(), 2);
        assert!(
            outcome
                .f1
                .paths
                .iter()
                .all(|p| p.fee_only_cash.is_some() && p.conditional_pnl.is_none())
        );
        match case {
            MarkCase::FundingLate => assert!(outcome.f1.unknown_settlements > 0),
            MarkCase::FundingDelayed => assert_eq!(outcome.f1.unexpected_relevant, 1),
            _ => unreachable!(),
        }
    }
}

#[test]
fn financial_outcome_preserves_the_first_action_and_waits_for_the_funding_window() {
    use futures_lab::{
        ScreenArchiveExitPriceModel, ScreenArchiveExitReason, ScreenArchiveExitScenario,
        ScreenArchiveFinancialMode, ScreenArchiveFinancialScenario, ScreenArchiveFundingClock,
        create_screen_archive_financial_positions,
    };
    let (data, config, scenario) = archive_mark_fixture(PositionSide::Long, MarkCase::Financial);
    let at = config.run_as_of_ms;
    let (cost, spec, terms) = archive_position_inputs_with_interval(120);
    let mode = ScreenArchiveFinancialMode {
        minute_clock: None,
        funding_clock: ScreenArchiveFundingClock {
            scenario_id: "settled".into(),
            registered_at_ms: at,
            rate_delay_ms: 100,
        },
        exit_scenario: ScreenArchiveExitScenario {
            source_ref: "reference".into(),
            registered_at_ms: at,
            price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
        },
        financial_scenario: ScreenArchiveFinancialScenario {
            source_ref: "limits".into(),
            registered_at_ms: at,
            week_anchor_ms: ABASE,
        },
    };
    let mut session =
        create_screen_archive_financial_positions(&data, config, scenario, account("100"), mode)
            .unwrap();
    assert!(position_warmup(&mut session, &cost, Some(&spec), &terms).pending);
    session.resolve(ASIGNAL + 400).unwrap();
    observe_archive_mark(&mut session, ASIGNAL, &terms);
    let row = observe_archive_mark(&mut session, ASIGNAL + HOUR, &terms);
    let first = row.outcome.unwrap();
    assert_eq!(
        first.f1.first_trigger.unwrap().reason,
        ScreenArchiveExitReason::Financial
    );
    assert!(first.f1.funding_pending);
    assert!(first.f1.paths[0].conditional_pnl.is_none());
    let last = observe_archive_mark(&mut session, ASIGNAL + 2 * HOUR, &terms)
        .outcome
        .unwrap();
    assert_eq!(last.f1.first_trigger, first.f1.first_trigger);
    assert_eq!(
        last.f1.paths[0].fee_only_cash,
        first.f1.paths[0].fee_only_cash
    );
    assert!(!last.f1.funding_pending);
    assert_eq!(last.f1.included_settlements, 1);
    assert_eq!(last.f1.known_funding, first.f1.known_funding);
    assert!(last.f1.paths[0].conditional_pnl.is_some());
    assert!(!last.confirmation_eligible);
}

fn fold_fixture() -> (
    futures_lab::SelectionFold,
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    futures_lab::FoldOpeningScenario,
) {
    fold_fixture_for(futures_lab::DatasetPartition::Validation1)
}

fn fold_fixture_for(
    partition: futures_lab::DatasetPartition,
) -> (
    futures_lab::SelectionFold,
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    futures_lab::FoldOpeningScenario,
) {
    fold_fixture_with_mark(partition, None, None, None)
}

fn fold_fixture_with_mark(
    partition: futures_lab::DatasetPartition,
    mark_22: Option<(&str, &str, &str, &str)>,
    omit_mark_hour: Option<u64>,
    omit_contract_hour: Option<u64>,
) -> (
    futures_lab::SelectionFold,
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    futures_lab::FoldOpeningScenario,
) {
    fold_fixture_with_funding(
        partition,
        mark_22,
        omit_mark_hour,
        omit_contract_hour,
        24,
        &[],
    )
}

fn fold_fixture_with_funding(
    partition: futures_lab::DatasetPartition,
    mark_22: Option<(&str, &str, &str, &str)>,
    omit_mark_hour: Option<u64>,
    omit_contract_hour: Option<u64>,
    hours: u64,
    funding: &[(u64, &str)],
) -> (
    futures_lab::SelectionFold,
    futures_lab::VerifiedDataset,
    futures_lab::ScreenArchiveRequest,
    futures_lab::FoldOpeningScenario,
) {
    use futures_lab::{
        DatasetClass, DatasetRecord, DatasetRecordKind, DatasetSpec, ScreenArchiveClock,
        ScreenArchiveRequest, SelectionFold, read_dataset, seal_dataset,
    };
    let fold = SelectionFold::new(partition).unwrap();
    let w = fold.window();
    let start = w.start_ms;
    let cutoff = w.end_exclusive_ms + HOUR;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(w.partition.path_name())).unwrap();
    let mut rows = Vec::new();
    for i in 0..hours {
        let (h, l, close) = match i {
            20 => ("105", "100", "104"),
            21 => ("109", "104", "108"),
            22 => ("113", "108", "112"),
            _ => ("101", "99", "100"),
        };
        for mark in [false, true] {
            if (mark && omit_mark_hour == Some(i)) || (!mark && omit_contract_hour == Some(i)) {
                continue;
            }
            let payload = if mark {
                {
                    let (o, h, l, c) = if i == 22 {
                        mark_22.unwrap_or((close, h, l, close))
                    } else if i == 21 && mark_22.is_some() {
                        ("108", "130", "95", "108")
                    } else {
                        (close, h, l, close)
                    };
                    serde_json::json!({"open":o,"high":h,"low":l,"close":c})
                }
            } else {
                serde_json::json!({"open":close,"high":h,"low":l,"close":close,"volume_base":"1","turnover_quote":"100"})
            };
            rows.push(Ok(DatasetRecord {
                source_ref: format!("fixture:fold-opening-{i}-{mark}"),
                source_sha256: "b".repeat(64),
                sequence: i * 2 + u64::from(mark) + 1,
                symbol: "ETHUSDT".into(),
                kind: if mark {
                    DatasetRecordKind::MarkCandle
                } else {
                    DatasetRecordKind::ContractCandle
                },
                start_ms: start + i * HOUR,
                effective_at_ms: start + (i + 1) * HOUR,
                available_at_ms: cutoff,
                payload,
            }));
        }
    }
    for (i, (hour, rate)) in funding.iter().enumerate() {
        let at = start + hour * HOUR;
        rows.push(Ok(DatasetRecord {
            source_ref: format!("fixture:fold-settled-{hour}"),
            source_sha256: "d".repeat(64),
            sequence: 1000 + i as u64,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::SettledFunding,
            start_ms: at,
            effective_at_ms: at,
            available_at_ms: cutoff,
            payload: serde_json::json!({"settled_rate":rate}),
        }));
    }
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition: w.partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: start,
            end_exclusive_ms: w.end_exclusive_ms,
            exclusions: vec![],
        },
        rows,
    )
    .unwrap();
    let data = read_dataset(dir.path(), &pin).unwrap();
    let request = ScreenArchiveRequest {
        symbol: "ETHUSDT".into(),
        start_ms: start,
        end_exclusive_ms: w.end_exclusive_ms,
        latency: ScreenLatency::Ms250,
        clock: ScreenArchiveClock {
            scenario_id: "fixture:fold-opening-clock".into(),
            registered_at_ms: cutoff,
            archive_as_of_ms: cutoff,
            contract_delay_ms: 100,
            mark_delay_ms: 150,
            decision_delay_ms: 150,
        },
        run_as_of_ms: cutoff,
    };
    let mut cost = costs();
    cost.available_at_ms = start - 1;
    let mut instrument = spec();
    instrument.effective_from_ms = start - 1;
    instrument.available_at_ms = start - 1;
    instrument.effective_until_ms = start + 30 * 24 * HOUR;
    instrument.value.launch_time_ms = start - 1000;
    let scenario = futures_lab::FoldOpeningScenario {
        entry: ScreenEntryScenario {
            source_ref: "fixture:fold-opening-entry".into(),
            registered_at_ms: cutoff,
            price_model: ScreenEntryPriceModel::ReferenceProxy,
        },
        account: futures_lab::ScreenArchiveAccountScenario {
            source_ref: "fixture:fold-opening-account".into(),
            registered_at_ms: cutoff,
            initial_balance: d("100"),
        },
        costs: Some(cost),
        reduction: None,
        funding_clock: None,
        spec: Some(instrument),
        fees: vec![fold_version(
            start,
            FeeRates {
                maker_rate: d("0"),
                taker_rate: d("0.00055"),
            },
        )],
        tiers: vec![fold_version(
            start,
            RiskSchedule {
                tiers: vec![tier(1, "1000000", "0.5", "50", "0")],
            },
        )],
        intervals: vec![fold_version(
            start,
            FundingInterval {
                minutes: 480,
                anchor_ms: start,
            },
        )],
    };
    (fold, data, request, scenario)
}

fn fold_version<T>(start: u64, value: T) -> TermVersion<T> {
    let mut v = version(value);
    v.effective_from_ms = start - 1;
    v.available_at_ms = start - 1;
    v.effective_until_ms = start + 30 * 24 * HOUR;
    v
}

fn fold_opening_warmup(
    session: &mut futures_lab::FoldOpeningSession<'_>,
    start: u64,
) -> futures_lab::FoldOpeningObservation {
    let mut last = None;
    for i in 0..21 {
        last = Some(session.observe(start + i * HOUR).unwrap());
    }
    last.unwrap()
}

#[test]
fn fold_opening_lifecycle_freezes_private_size_and_blocks_add_on() {
    use futures_lab::{
        FoldOpeningPhase, FoldOutcomeDecision, ScreenEntryOutcome, create_selection_opening,
    };
    let (fold, data, request, scenario) = fold_fixture();
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    assert!(!session.source_header().all_eligible_hours_assume_flat);
    assert_eq!(
        session.source_header().model_version,
        "F1-fold-opening-source-v1"
    );
    assert_eq!(session.phase(), FoldOpeningPhase::Flat);
    assert_eq!(session.scenario().account.initial_balance, d("100"));
    assert_eq!(session.source_header().current.dataset, *data.reference());
    let mut row = fold_opening_warmup(&mut session, start);
    assert_eq!(row.phase, FoldOpeningPhase::Pending);
    let sizing = row.sizing.as_mut().unwrap();
    assert_eq!(sizing.selected.as_ref().unwrap().quantity, d("0.05"));
    sizing.selected.as_mut().unwrap().quantity = d("10");
    row.candidate
        .archive
        .as_mut()
        .unwrap()
        .row
        .candidate
        .as_mut()
        .unwrap()
        .stop = d("1");
    assert_eq!(
        session.resolve(signal + 399).unwrap().phase,
        FoldOpeningPhase::Pending
    );
    assert!(session.position().is_none());
    let open = session.resolve(signal + 400).unwrap();
    assert_eq!(open.entry.outcome, ScreenEntryOutcome::Conditional);
    assert_eq!(open.phase, FoldOpeningPhase::OpenUnresolved);
    assert_eq!(
        open.outcome_timing,
        Some(FoldOutcomeDecision::ExcludedUnresolved)
    );
    assert!(!open.confirmation_eligible);
    let p = open.position.unwrap();
    assert_eq!(p.quantity, d("0.05"));
    assert_eq!(p.entry_price, d("104.06"));
    assert_eq!(p.stop, d("99.7"));
    assert_eq!(p.first_fill_effective_ms, signal + 400);
    let next = session.observe(signal).unwrap();
    assert_eq!(next.phase, FoldOpeningPhase::OpenUnresolved);
    assert!(next.sizing.is_none());
    let row = next.candidate.archive.unwrap().row;
    assert!(row.trend.unwrap().breakout.is_some());
    assert!(row.candidate.is_none());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
    assert!(session.resolve(signal + HOUR + 150).is_err());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

#[test]
fn fold_opening_expiry_requires_a_new_current_hour() {
    use futures_lab::{FoldOpeningPhase, ScreenEntryOutcome, create_selection_opening};
    let (fold, data, request, scenario) = fold_fixture();
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    assert_eq!(
        fold_opening_warmup(&mut session, start).phase,
        FoldOpeningPhase::Pending
    );
    let expired = session.resolve(signal + 2000).unwrap();
    assert_eq!(expired.phase, FoldOpeningPhase::Flat);
    assert_eq!(expired.entry.outcome, ScreenEntryOutcome::Unknown);
    assert!(expired.position.is_none());
    assert!(expired.outcome_timing.is_none());
    let next = session.observe(signal).unwrap();
    assert_eq!(next.phase, FoldOpeningPhase::Pending);
    assert_eq!(
        next.candidate
            .archive
            .unwrap()
            .row
            .candidate
            .unwrap()
            .signal_effective_ms,
        signal + HOUR
    );
}

#[test]
fn fold_opening_cannot_advance_pending_and_missing_terms_keep_flat() {
    use futures_lab::{FoldOpeningPhase, create_selection_opening};
    let (fold, data, request, scenario) = fold_fixture();
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let mut pending =
        create_selection_opening(&fold, &data, None, request.clone(), scenario.clone()).unwrap();
    assert_eq!(
        fold_opening_warmup(&mut pending, start).phase,
        FoldOpeningPhase::Pending
    );
    assert!(pending.observe(signal).is_err());
    assert!(pending.resolve(signal + 400).is_err());
    assert_eq!(pending.phase(), FoldOpeningPhase::Pending);
    let mut missing = scenario;
    missing.spec = None;
    let mut flat = create_selection_opening(&fold, &data, None, request, missing).unwrap();
    let row = fold_opening_warmup(&mut flat, start);
    assert_eq!(row.phase, FoldOpeningPhase::Flat);
    assert_eq!(
        row.sizing.unwrap().disposition,
        ScreenSizingDisposition::Unknown
    );
    assert!(flat.position().is_none());
    assert!(flat.resolve(signal + 400).is_err());
}

#[test]
fn fold_opening_pre_margin_model_history_is_not_treated_as_feasible() {
    use futures_lab::{DatasetPartition, FoldOpeningPhase, create_selection_opening};
    let (fold, data, request, scenario) = fold_fixture_for(DatasetPartition::Preparation);
    let start = fold.window().start_ms;
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    let row = fold_opening_warmup(&mut session, start);
    assert_eq!(row.phase, FoldOpeningPhase::Flat);
    assert_eq!(
        row.sizing.unwrap().unknown,
        Some(ScreenSizingUnknown::UnsupportedMarginModel)
    );
    assert!(session.position().is_none());
}

#[test]
fn fold_opening_does_not_resolve_on_or_after_right_boundary() {
    use futures_lab::{Error, FoldOpeningPhase, create_selection_opening};
    let (fold, data, request, scenario) = fold_fixture();
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let end = fold.window().end_exclusive_ms;
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    assert_eq!(
        fold_opening_warmup(&mut session, start).phase,
        FoldOpeningPhase::Pending
    );
    assert!(matches!(
        session.resolve(end),
        Err(Error::InvalidValidationTiming)
    ));
    assert_eq!(session.phase(), FoldOpeningPhase::Pending);
    assert!(session.position().is_none());
    assert!(session.resolve(signal + 400).is_err());
}

#[test]
fn fold_reduction_selects_registered_path_only_after_complete_bar() {
    use futures_lab::{
        DatasetPartition, FoldOpeningPhase, FoldReductionScenario, FoldReductionStatus,
        FoldReductionVariant, ScreenPathOrder, ScreenTriggerReason, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    for (variant, path, reason) in [
        (
            FoldReductionVariant::F1,
            ScreenPathOrder::HighThenLow,
            ScreenTriggerReason::Stop,
        ),
        (
            FoldReductionVariant::F2,
            ScreenPathOrder::HighThenLow,
            ScreenTriggerReason::Profit,
        ),
        (
            FoldReductionVariant::F2,
            ScreenPathOrder::LowThenHigh,
            ScreenTriggerReason::Stop,
        ),
    ] {
        scenario.reduction = Some(FoldReductionScenario {
            source_ref: "fixture:reduction".into(),
            registered_at_ms: request.run_as_of_ms,
            variant,
            path,
            pricing: None,
        });
        let mut session =
            create_selection_opening(&fold, &data, None, request.clone(), scenario.clone())
                .unwrap();
        fold_opening_warmup(&mut session, start);
        session.resolve(signal + 400).unwrap();
        let partial = session.observe(signal).unwrap().reduction.unwrap();
        assert_eq!(partial.status, FoldReductionStatus::UnknownInterval);
        assert_eq!(
            partial.unknown,
            Some(futures_lab::FoldReductionUnknown::PartialEntryHour)
        );
        assert!(partial.intent.is_none());
        let row = session.observe(signal + HOUR).unwrap();
        assert_eq!(row.phase, FoldOpeningPhase::ReductionUnresolved);
        assert!(row.sizing.is_none());
        let report = row.reduction.unwrap();
        assert_eq!(report.status, FoldReductionStatus::FirstIntent);
        assert!(report.conditional_on_survival);
        assert_eq!(report.unknown_bar_count, 1);
        assert!(!report.risk_path_verified);
        let mut intent = report.intent.unwrap();
        assert_eq!(intent.trigger.reason, reason);
        assert_eq!(intent.quantity, d("0.05"));
        assert!(intent.reduce_only);
        assert_eq!(intent.stop, d("99.7"));
        assert_eq!(intent.observed_at_ms, signal + 2 * HOUR + 150);
        assert_eq!(intent.earliest_model_action_ms, signal + 2 * HOUR + 400);
        assert_eq!(intent.mark_source.record.start_ms, signal + HOUR);
        let original_intent = intent.clone();
        intent.quantity = d("999");
        let later = session
            .observe(signal + 2 * HOUR)
            .unwrap()
            .reduction
            .unwrap();
        assert_eq!(later.status, FoldReductionStatus::PriorIntentUnresolved);
        assert_eq!(later.intent.unwrap(), original_intent);
        assert_eq!(session.position().unwrap().quantity, d("0.05"));
        assert_eq!(session.phase(), FoldOpeningPhase::ReductionUnresolved);
    }
}

#[test]
fn fold_reduction_does_not_invent_trigger_or_accept_late_registration() {
    use futures_lab::{
        FoldReductionScenario, FoldReductionStatus, FoldReductionVariant, ScreenPathOrder,
        create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture();
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    scenario.reduction = Some(FoldReductionScenario {
        source_ref: "fixture:reduction".into(),
        registered_at_ms: request.run_as_of_ms + 1,
        variant: FoldReductionVariant::F1,
        path: ScreenPathOrder::LowThenHigh,
        pricing: None,
    });
    assert!(
        create_selection_opening(&fold, &data, None, request.clone(), scenario.clone()).is_err()
    );
    scenario.reduction.as_mut().unwrap().registered_at_ms = request.run_as_of_ms;
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    let no_trigger = session.observe(signal + HOUR).unwrap().reduction.unwrap();
    assert_eq!(no_trigger.status, FoldReductionStatus::NoTrigger);
    assert!(no_trigger.intent.is_none());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

#[test]
fn fold_reduction_missing_mark_remains_unknown_and_cannot_reopen() {
    use futures_lab::{
        DatasetPartition, FoldReductionScenario, FoldReductionStatus, FoldReductionUnknown,
        FoldReductionVariant, ScreenPathOrder, create_selection_opening,
    };
    let (fold, data, request, mut scenario) =
        fold_fixture_with_mark(DatasetPartition::Validation1, None, Some(22), None);
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    scenario.reduction = Some(FoldReductionScenario {
        source_ref: "fixture:reduction".into(),
        registered_at_ms: request.run_as_of_ms,
        variant: FoldReductionVariant::F1,
        path: ScreenPathOrder::LowThenHigh,
        pricing: None,
    });
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    let row = session.observe(signal + HOUR).unwrap();
    assert!(row.sizing.is_none());
    let report = row.reduction.unwrap();
    assert_eq!(report.status, FoldReductionStatus::UnknownInterval);
    assert_eq!(
        report.unknown,
        Some(FoldReductionUnknown::MissingFromSnapshot)
    );
    assert_eq!(report.unknown_bar_count, 2);
    assert!(report.intent.is_none());
    let report = session
        .observe(signal + 2 * HOUR)
        .unwrap()
        .reduction
        .unwrap();
    assert_eq!(report.status, FoldReductionStatus::FirstIntent);
    assert!(report.conditional_on_survival);
    assert_eq!(report.unknown_bar_count, 2);
    assert!(!report.execution_verified);
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

fn fold_priced_reduction(scenario: &mut futures_lab::FoldOpeningScenario, cutoff: u64) {
    use futures_lab::{
        FoldReductionPricingScenario, FoldReductionScenario, FoldReductionVariant,
        ScreenArchiveExitPriceModel, ScreenPathOrder,
    };
    scenario.reduction = Some(FoldReductionScenario {
        source_ref: "fixture:reduction".into(),
        registered_at_ms: cutoff,
        variant: FoldReductionVariant::F1,
        path: ScreenPathOrder::LowThenHigh,
        pricing: Some(FoldReductionPricingScenario {
            source_ref: "fixture:reduction-price".into(),
            registered_at_ms: cutoff,
            price_model: ScreenArchiveExitPriceModel::ContractCloseReferenceProxy,
        }),
    });
}

#[test]
fn fold_reduction_prices_frozen_reference_only_at_registered_action_time() {
    use futures_lab::{
        DatasetPartition, FoldOpeningPhase, FoldReductionOutcome, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let decision = signal + 2 * HOUR + 150;
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    let mut report = session.observe(signal + HOUR).unwrap().reduction.unwrap();
    report.intent.as_mut().unwrap().quantity = d("1");
    let early = session.resolve_reduction(decision + 249).unwrap();
    assert_eq!(early.outcome, FoldReductionOutcome::Pending);
    assert!(early.fill.is_none());
    let mut resolved = session.resolve_reduction(decision + 250).unwrap();
    assert_eq!(resolved.outcome, FoldReductionOutcome::Conditional);
    assert_eq!(resolved.reference.as_ref().unwrap().price, d("112"));
    assert_eq!(
        resolved.reference.as_ref().unwrap().source.record.start_ms,
        signal + HOUR
    );
    assert_eq!(
        resolved
            .reference
            .as_ref()
            .unwrap()
            .source
            .modeled_available_at_ms,
        signal + 2 * HOUR + 100
    );
    let fill = resolved.fill.as_mut().unwrap();
    assert_eq!(fill.quantity, d("0.05"));
    assert_eq!(fill.modeled_effective_ms, decision + 250);
    assert_eq!(fill.model_available_ms, decision + 250);
    assert_eq!(fill.cash.proxy_exit_price, d("111.94"));
    assert_eq!(fill.cash.gross_pnl, d("0.394"));
    assert_eq!(fill.cash.closing_fee, d("0.00307835"));
    assert_eq!(fill.conditional_remaining_quantity, d("0"));
    assert!(!resolved.reconciled);
    assert!(!resolved.execution_verified);
    assert!(!resolved.funding_included);
    fill.quantity = d("999");
    let next = session.observe(signal + 2 * HOUR).unwrap();
    assert_eq!(next.phase, FoldOpeningPhase::ReductionUnresolved);
    assert!(next.sizing.is_none());
    assert_eq!(
        next.reduction
            .unwrap()
            .resolution
            .unwrap()
            .fill
            .unwrap()
            .quantity,
        d("0.05")
    );
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
    assert!(session.resolve_reduction(decision + 251).is_err());
}

#[test]
fn fold_reduction_missing_contract_has_no_mark_price_fallback() {
    use futures_lab::{
        DatasetPartition, FoldReductionOutcome, FoldReductionResolutionUnknown,
        create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        Some(22),
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    session.observe(signal + HOUR).unwrap();
    let resolved = session.resolve_reduction(signal + 2 * HOUR + 400).unwrap();
    assert_eq!(resolved.outcome, FoldReductionOutcome::Unknown);
    assert_eq!(
        resolved.unknown,
        Some(FoldReductionResolutionUnknown::ContractReferenceUnavailable)
    );
    assert!(resolved.reference.is_none());
    assert!(resolved.fill.is_none());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

#[test]
fn fold_reduction_priced_resolution_cannot_skip_or_expire_into_fill() {
    use futures_lab::{
        DatasetPartition, FoldReductionOutcome, FoldReductionResolutionUnknown,
        create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let decision = signal + 2 * HOUR + 150;
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    for advance in [false, true] {
        let mut session =
            create_selection_opening(&fold, &data, None, request.clone(), scenario.clone())
                .unwrap();
        fold_opening_warmup(&mut session, start);
        session.resolve(signal + 400).unwrap();
        session.observe(signal).unwrap();
        session.observe(signal + HOUR).unwrap();
        if advance {
            assert!(session.observe(signal + 2 * HOUR).is_err());
            assert!(session.resolve_reduction(decision + 250).is_err());
        } else {
            let expired = session.resolve_reduction(decision + 2001).unwrap();
            assert_eq!(expired.outcome, FoldReductionOutcome::Unknown);
            assert_eq!(
                expired.unknown,
                Some(FoldReductionResolutionUnknown::Expired)
            );
            assert!(expired.fill.is_none());
        }
        assert_eq!(session.position().unwrap().quantity, d("0.05"));
    }
}

#[test]
fn fold_reduction_rejects_bad_price_registration_and_out_of_bound_proxy() {
    use futures_lab::{
        DatasetPartition, FoldReductionOutcome, FoldReductionResolutionUnknown,
        ScreenArchiveExitPriceModel, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let price = scenario
        .reduction
        .as_mut()
        .unwrap()
        .pricing
        .as_mut()
        .unwrap();
    price.registered_at_ms = request.run_as_of_ms + 1;
    assert!(
        create_selection_opening(&fold, &data, None, request.clone(), scenario.clone()).is_err()
    );
    let price = scenario
        .reduction
        .as_mut()
        .unwrap()
        .pricing
        .as_mut()
        .unwrap();
    price.registered_at_ms = request.run_as_of_ms;
    price.price_model = ScreenArchiveExitPriceModel::Unpriced;
    assert!(
        create_selection_opening(&fold, &data, None, request.clone(), scenario.clone()).is_err()
    );
    scenario
        .reduction
        .as_mut()
        .unwrap()
        .pricing
        .as_mut()
        .unwrap()
        .price_model = ScreenArchiveExitPriceModel::ContractCloseReferenceProxy;
    scenario.spec.as_mut().unwrap().value.max_price = d("110");
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    session.observe(signal + HOUR).unwrap();
    let result = session.resolve_reduction(signal + 2 * HOUR + 400).unwrap();
    assert_eq!(result.outcome, FoldReductionOutcome::Unknown);
    assert_eq!(
        result.unknown,
        Some(FoldReductionResolutionUnknown::OutsideFrozenPriceOrLimit)
    );
    assert!(result.fill.is_none());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

#[test]
fn fold_reduction_resolution_rejects_backdated_or_boundary_availability() {
    use futures_lab::{DatasetPartition, create_selection_opening};
    let (fold, data, request, mut scenario) = fold_fixture_with_mark(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    let decision = signal + 2 * HOUR + 150;
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    for invalid in [decision + 1, fold.window().end_exclusive_ms] {
        let mut session =
            create_selection_opening(&fold, &data, None, request.clone(), scenario.clone())
                .unwrap();
        fold_opening_warmup(&mut session, start);
        session.resolve(signal + 400).unwrap();
        session.observe(signal).unwrap();
        session.observe(signal + HOUR).unwrap();
        session.resolve_reduction(decision + 100).unwrap();
        assert!(session.resolve_reduction(invalid).is_err());
        assert_eq!(session.position().unwrap().quantity, d("0.05"));
    }
}

#[test]
fn fold_funding_uses_private_settlement_and_not_earlier_mark_trigger() {
    use futures_lab::{
        DatasetPartition, FoldFundingExposure, ScreenArchiveFundingClock, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_funding(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
        26,
        &[(22, "0.0001"), (23, "0.0001")],
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    scenario.intervals[0].value.anchor_ms = start + 6 * HOUR;
    scenario.funding_clock = Some(ScreenArchiveFundingClock {
        scenario_id: "fixture:fold-funding".into(),
        registered_at_ms: request.run_as_of_ms,
        rate_delay_ms: 120,
    });
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    assert!(session.source_header().current.funding_clock.is_some());
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    let early = session.observe(signal).unwrap().funding.unwrap();
    assert_eq!(early.next_expected_settlement_ms, Some(start + 22 * HOUR));
    assert!(early.settlements.is_empty());
    let row = session.observe(signal + HOUR).unwrap();
    let batch = row.funding.unwrap();
    assert_eq!(batch.settlements.len(), 1);
    let r = &batch.settlements[0];
    assert_eq!(r.settlement_ms, start + 22 * HOUR);
    assert_eq!(r.exposure, FoldFundingExposure::ConditionalFull);
    assert_eq!(r.settled_rate, Some(d("0.0001")));
    assert_eq!(r.mark_minimum, Some(d("95")));
    assert_eq!(r.mark_maximum, Some(d("130")));
    let range = r.conditional_cash_range.as_ref().unwrap();
    assert_eq!(range.minimum, d("-0.00065"));
    assert_eq!(range.maximum, d("-0.000475"));
    assert!(!batch.money_applied);
    session.resolve_reduction(signal + 2 * HOUR + 400).unwrap();
    let next = session.observe(signal + 2 * HOUR).unwrap().funding.unwrap();
    assert!(next.settlements.is_empty());
    assert_eq!(next.unexpected.len(), 1);
    assert_eq!(next.unexpected[0].settlement_ms, start + 23 * HOUR);
    let later = session.observe(signal + 3 * HOUR).unwrap().funding.unwrap();
    assert!(later.settlements.is_empty());
    assert!(later.unexpected.is_empty());
    assert_eq!(session.position().unwrap().quantity, d("0.05"));
}

#[test]
fn fold_funding_boundary_at_model_fill_and_no_duplicate() {
    use futures_lab::{
        DatasetPartition, FoldFundingExposure, ScreenArchiveFundingClock, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_funding(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
        26,
        &[(23, "0.0001")],
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    scenario.intervals[0].value.anchor_ms = start + 7 * HOUR;
    scenario.funding_clock = Some(ScreenArchiveFundingClock {
        scenario_id: "fixture:fold-funding".into(),
        registered_at_ms: request.run_as_of_ms,
        rate_delay_ms: 120,
    });
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    assert!(
        session
            .observe(signal + HOUR)
            .unwrap()
            .funding
            .unwrap()
            .settlements
            .is_empty()
    );
    session.resolve_reduction(signal + 2 * HOUR + 400).unwrap();
    let batch = session.observe(signal + 2 * HOUR).unwrap().funding.unwrap();
    assert_eq!(batch.settlements.len(), 1);
    let r = &batch.settlements[0];
    assert_eq!(r.exposure, FoldFundingExposure::BoundaryInclusionUnknown);
    assert_eq!(
        r.conditional_cash_range.as_ref().unwrap().minimum,
        d("-0.00065")
    );
    assert_eq!(r.conditional_cash_range.as_ref().unwrap().maximum, d("0"));
    assert_eq!(
        r.conditional_close_effective_ms,
        Some(signal + 2 * HOUR + 400)
    );
    assert!(
        session
            .observe(signal + 3 * HOUR)
            .unwrap()
            .funding
            .unwrap()
            .settlements
            .is_empty()
    );
}

#[test]
fn fold_funding_missing_rate_or_mark_never_becomes_zero() {
    use futures_lab::{
        DatasetPartition, FoldFundingExposure, ScreenArchiveFundingClock, create_selection_opening,
    };
    for (missing_mark, funding) in [(None, vec![]), (Some(21), vec![(22, "0.0001")])] {
        let (fold, data, request, mut scenario) = fold_fixture_with_funding(
            DatasetPartition::Validation1,
            Some(("108", "130", "95", "108")),
            missing_mark,
            None,
            26,
            &funding,
        );
        let start = fold.window().start_ms;
        let signal = start + 21 * HOUR;
        scenario.intervals[0].value.anchor_ms = start + 6 * HOUR;
        scenario.funding_clock = Some(ScreenArchiveFundingClock {
            scenario_id: "fixture:fold-funding".into(),
            registered_at_ms: request.run_as_of_ms,
            rate_delay_ms: 120,
        });
        fold_priced_reduction(&mut scenario, request.run_as_of_ms);
        let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
        fold_opening_warmup(&mut session, start);
        session.resolve(signal + 400).unwrap();
        session.observe(signal).unwrap();
        let batch = session.observe(signal + HOUR).unwrap().funding.unwrap();
        let r = &batch.settlements[0];
        assert_eq!(r.exposure, FoldFundingExposure::ConditionalFull);
        assert!(r.conditional_cash_range.is_none());
        if missing_mark.is_some() {
            assert!(r.mark_minimum.is_none());
        } else {
            assert!(r.rate_unknown.is_some());
        }
    }
}

#[test]
fn fold_funding_excludes_after_conditional_close_without_decoding_rate() {
    use futures_lab::{
        DatasetPartition, FoldFundingExposure, ScreenArchiveFundingClock, create_selection_opening,
    };
    let (fold, data, request, mut scenario) = fold_fixture_with_funding(
        DatasetPartition::Validation1,
        Some(("108", "130", "95", "108")),
        None,
        None,
        26,
        &[
            (24, "invalid-unneeded-rate"),
            (25, "invalid-unexpected-after-close"),
        ],
    );
    let start = fold.window().start_ms;
    let signal = start + 21 * HOUR;
    scenario.funding_clock = Some(ScreenArchiveFundingClock {
        scenario_id: "fixture:fold-funding".into(),
        registered_at_ms: request.run_as_of_ms,
        rate_delay_ms: 120,
    });
    fold_priced_reduction(&mut scenario, request.run_as_of_ms);
    let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
    fold_opening_warmup(&mut session, start);
    session.resolve(signal + 400).unwrap();
    session.observe(signal).unwrap();
    session.observe(signal + HOUR).unwrap();
    session.resolve_reduction(signal + 2 * HOUR + 400).unwrap();
    session.observe(signal + 2 * HOUR).unwrap();
    let batch = session.observe(signal + 3 * HOUR).unwrap().funding.unwrap();
    let r = &batch.settlements[0];
    assert_eq!(r.settlement_ms, start + 24 * HOUR);
    assert_eq!(r.exposure, FoldFundingExposure::AfterConditionalClose);
    assert!(r.settled_rate.is_none());
    assert!(r.mark_bars.is_empty());
    assert!(r.conditional_cash_range.is_none());
    assert!(batch.unexpected.is_empty());
    assert!(
        session
            .observe(signal + 4 * HOUR)
            .unwrap()
            .funding
            .unwrap()
            .unexpected
            .is_empty()
    );
}

#[test]
fn fold_funding_opening_boundary_and_unresolved_reduction_are_not_full_cash() {
    use futures_lab::{
        DatasetPartition, FoldFundingExposure, ScreenArchiveFundingClock, create_selection_opening,
    };
    for (hour, anchor, expected) in [
        (21, 5, FoldFundingExposure::BoundaryInclusionUnknown),
        (23, 7, FoldFundingExposure::ReductionUnresolved),
    ] {
        let (fold, data, request, mut scenario) = fold_fixture_with_funding(
            DatasetPartition::Validation1,
            Some(("108", "130", "95", "108")),
            None,
            None,
            26,
            &[(hour, "0.0001")],
        );
        let start = fold.window().start_ms;
        let signal = start + 21 * HOUR;
        scenario.intervals[0].value.anchor_ms = start + anchor * HOUR;
        scenario.funding_clock = Some(ScreenArchiveFundingClock {
            scenario_id: "fixture:fold-funding".into(),
            registered_at_ms: request.run_as_of_ms,
            rate_delay_ms: 120,
        });
        fold_priced_reduction(&mut scenario, request.run_as_of_ms);
        scenario.reduction.as_mut().unwrap().pricing = None;
        let mut session = create_selection_opening(&fold, &data, None, request, scenario).unwrap();
        fold_opening_warmup(&mut session, start);
        session.resolve(signal + 400).unwrap();
        let mut observed = None;
        for i in 21..=hour {
            let batch = session.observe(start + i * HOUR).unwrap().funding.unwrap();
            if let Some(r) = batch.settlements.into_iter().next() {
                observed = Some(r);
            }
        }
        let r = observed.unwrap();
        assert_eq!(r.exposure, expected);
        if hour == 21 {
            assert_eq!(r.conditional_cash_range.unwrap().maximum, d("0"));
        } else {
            assert!(r.conditional_cash_range.is_none());
        }
    }
}
