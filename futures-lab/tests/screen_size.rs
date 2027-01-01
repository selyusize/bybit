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

#[test]
fn archived_candidate_size_retains_receipt_and_is_not_actual_admission() {
    use futures_lab::{
        DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind, DatasetSpec,
        ScreenArchiveClock, ScreenArchiveInput, ScreenArchiveRequest,
        create_screen_archive_entries, read_dataset, seal_dataset,
    };
    use serde_json::json;
    const ABASE: u64 = 489_000 * HOUR;
    const ASIGNAL: u64 = ABASE + 21 * HOUR;
    const SNAPSHOT: u64 = ABASE + 30 * HOUR;
    let dir = tempfile::tempdir().unwrap();
    let partition = DatasetPartition::Preparation;
    std::fs::create_dir(dir.path().join(partition.path_name())).unwrap();
    let rows=(0..24).flat_map(|i|{
        let (h,l,c)=if i==20{("105","100","104")}else{("101","99","100")};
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
