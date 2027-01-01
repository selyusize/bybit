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
    use futures_lab::{
        DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind, DatasetSpec,
        ScreenArchiveClock, ScreenArchiveRequest, read_dataset, seal_dataset,
    };
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Preparation;
    std::fs::create_dir(dir.path().join(partition.path_name())).unwrap();
    let rows=(0..24).flat_map(|i|{
        let (h,l,c)=match (i,side) {
            (20, PositionSide::Long)=>("105","100","104"),
            (21, PositionSide::Long)=>("107","103","106"),
            (20, PositionSide::Short)=>("95","94","94"),
            (21, PositionSide::Short)=>("94","90","92"),
            _=>("101","99","100"),
        };
        [false,true].map(|mark|{
            DatasetRecord{
                source_ref:format!("fixture-{i}-{mark}"),source_sha256:"a".repeat(64),sequence:i+1,symbol:"ETHUSDT".into(),
                kind:if mark{DatasetRecordKind::MarkCandle}else{DatasetRecordKind::ContractCandle},
                start_ms:ABASE+i*HOUR,effective_at_ms:ABASE+(i+1)*HOUR,available_at_ms:SNAPSHOT,
                payload:if mark{json!({"open":c,"high":h,"low":l,"close":c})}else{json!({"open":c,"high":h,"low":l,"close":c,"volume_base":"1","turnover_quote":"100"})},
            }
        })
    });
    let pin = seal_dataset(
        dir.path(),
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: ABASE,
            end_exclusive_ms: ABASE + 24 * HOUR,
            exclusions: vec![],
        },
        rows.map(Ok),
    )
    .unwrap();
    let data = read_dataset(dir.path(), &pin).unwrap();
    let scenario = ScreenEntryScenario {
        registered_at_ms: SNAPSHOT + 1,
        ..scenario()
    };
    let config = ScreenArchiveRequest {
        symbol: "ETHUSDT".into(),
        start_ms: ABASE,
        end_exclusive_ms: ABASE + 24 * HOUR,
        latency: ScreenLatency::Ms250,
        clock: ScreenArchiveClock {
            scenario_id: "assumed-clock".into(),
            registered_at_ms: SNAPSHOT + 1,
            archive_as_of_ms: SNAPSHOT,
            contract_delay_ms: 100,
            mark_delay_ms: 150,
            decision_delay_ms: 150,
        },
        run_as_of_ms: SNAPSHOT + 2,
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
    let mut cost = costs();
    cost.available_at_ms = ABASE - 1;
    let mut spec = spec();
    spec.effective_from_ms = ABASE - 1;
    spec.available_at_ms = ABASE - 1;
    spec.effective_until_ms = ABASE + 30 * 24 * HOUR;
    spec.value.launch_time_ms = ABASE - 1000;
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
        minutes: 480,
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
