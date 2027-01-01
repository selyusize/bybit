use futures_lab::{
    Candle, CandleInterval, CandleKind, CandleValues, DatasetAvailability, PositionSide,
    ScreenBarRequest, ScreenCosts, ScreenLiquidation, ScreenOpenPosition, ScreenStatus,
    ScreenTriggerReason, ScreenUnknown, assess_screen_bar,
};
use rust_decimal::Decimal;

const HOUR: u64 = 3_600_000;
const START: u64 = 500_000 * HOUR;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn bar(open: &str, high: &str, low: &str, close: &str) -> Candle {
    Candle {
        start_ms: START,
        effective_at_ms: START + HOUR,
        available_at_ms: START + HOUR + 100,
        values: CandleValues {
            open: d(open),
            high: d(high),
            low: d(low),
            close: d(close),
            volume_base: None,
            turnover_quote: None,
        },
        receipt: "synthetic-mark".into(),
    }
}

fn position(side: PositionSide) -> ScreenOpenPosition {
    ScreenOpenPosition {
        side,
        quantity: d("1"),
        entry_price: d("100"),
        signal_effective_ms: START - HOUR,
        signal_available_ms: START - HOUR + 100,
        entry_decision_ms: START - HOUR + 100,
        first_fill_effective_ms: START - HOUR + 350,
        first_fill_available_ms: START - HOUR + 351,
        stop: if side == PositionSide::Long {
            d("95")
        } else {
            d("105")
        },
        profit: Some(if side == PositionSide::Long {
            d("110")
        } else {
            d("90")
        }),
    }
}

fn costs() -> ScreenCosts {
    ScreenCosts {
        source_ref: "registered-mark-proxy-scenario".into(),
        available_at_ms: START - HOUR - 1,
        tick_size: d("0.01"),
        adverse_fraction: d("0.0005"),
        open_fee_rate: d("0.00055"),
        close_fee_rate: d("0.00055"),
    }
}

fn liq(side: PositionSide) -> ScreenLiquidation {
    ScreenLiquidation::Threshold {
        mark_price: if side == PositionSide::Long {
            d("90")
        } else {
            d("120")
        },
        source_ref: "registered-boundary-scenario".into(),
        available_at_ms: START - 1,
    }
}

fn request<'a>(
    bar: Option<&'a Candle>,
    p: &'a ScreenOpenPosition,
    c: Option<&'a ScreenCosts>,
    l: &'a ScreenLiquidation,
) -> ScreenBarRequest<'a> {
    ScreenBarRequest {
        symbol: "ETHUSDT",
        availability: DatasetAvailability::SyntheticFixture,
        kind: CandleKind::Mark,
        interval: CandleInterval::Hour,
        expected_start_ms: START,
        as_of_ms: START + HOUR + 100,
        bar,
        position: p,
        costs: c,
        liquidation: l,
    }
}

#[test]
fn same_bar_stop_and_profit_are_ambiguous() {
    let b = bar("100", "112", "94", "105");
    let p = position(PositionSide::Long);
    let c = costs();
    let l = liq(p.side);
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert_eq!(r.status, ScreenStatus::ScenarioOnly);
    assert!(r.ambiguous);
    assert!(!r.execution_verified);
    assert!(!r.funding_included);
    assert_eq!(r.paths.len(), 2);
    let high = &r.paths[0];
    let low = &r.paths[1];
    assert_eq!(
        high.trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Profit
    );
    assert_eq!(high.trigger.as_ref().unwrap().mark_price, d("110"));
    assert_eq!(
        low.trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Stop
    );
    assert_eq!(low.trigger.as_ref().unwrap().mark_price, d("95"));
    assert_eq!(high.cash.as_ref().unwrap().proxy_exit_price, d("109.94"));
    assert_eq!(low.cash.as_ref().unwrap().proxy_exit_price, d("94.95"));
    assert_eq!(
        high.cash.as_ref().unwrap().pnl_after_fees_before_funding,
        d("9.824533")
    );
    assert_eq!(
        low.cash.as_ref().unwrap().pnl_after_fees_before_funding,
        d("-5.1572225")
    );
    let range = r.conditional_fee_only_range.unwrap();
    assert_eq!(range.worst, d("-5.1572225"));
    assert_eq!(range.best, d("9.824533"));
}

#[test]
fn short_paths_and_opening_gap_are_directional() {
    let p = position(PositionSide::Short);
    let c = costs();
    let l = liq(p.side);
    let b = bar("100", "106", "88", "96");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert!(r.ambiguous);
    assert_eq!(
        r.paths[0].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Stop
    );
    assert_eq!(
        r.paths[1].trigger.as_ref().unwrap().reason,
        ScreenTriggerReason::Profit
    );
    assert_eq!(
        r.paths[0].cash.as_ref().unwrap().proxy_exit_price,
        d("105.06")
    );
    assert_eq!(
        r.paths[1].cash.as_ref().unwrap().proxy_exit_price,
        d("90.05")
    );
    let b = bar("111", "112", "89", "90");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert!(!r.ambiguous);
    for path in r.paths {
        let t = path.trigger.unwrap();
        assert_eq!(t.reason, ScreenTriggerReason::Stop);
        assert_eq!(t.mark_price, d("111"));
        assert!(t.opening_gap);
        assert_eq!(t.leg, 0);
    }
}

#[test]
fn opening_gap_can_cross_liquidation_without_inventing_fill() {
    let p = position(PositionSide::Long);
    let c = costs();
    let l = liq(p.side);
    let b = bar("85", "108", "84", "100");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert_eq!(r.liquidation_touched, Some(true));
    assert!(r.conditional_fee_only_range.is_none());
    for x in r.paths {
        assert_eq!(x.trigger.unwrap().reason, ScreenTriggerReason::Liquidation);
        assert!(x.cash.is_none());
    }
    let b = bar("92", "111", "89", "100");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert_eq!(r.liquidation_touched, Some(true));
    assert!(r.conditional_fee_only_range.is_none());
    for x in r.paths {
        let t = x.trigger.unwrap();
        assert_eq!(t.reason, ScreenTriggerReason::Stop);
        assert_eq!(t.mark_price, d("92"));
        assert!(t.opening_gap);
    }
}

#[test]
fn future_bar_and_crossed_entry_time_never_authorize_intrabar_path() {
    let p = position(PositionSide::Long);
    let c = costs();
    let l = liq(p.side);
    let a = bar("100", "112", "94", "105");
    let b = bar("100", "300", "1", "50");
    let early = ScreenBarRequest {
        as_of_ms: START + HOUR + 99,
        ..request(Some(&a), &p, Some(&c), &l)
    };
    let r = assess_screen_bar(early).unwrap();
    assert_eq!(r.unknown, Some(ScreenUnknown::BarUnavailable));
    assert!(r.paths.is_empty());
    assert!(r.bar.is_none());
    let other = assess_screen_bar(ScreenBarRequest {
        bar: Some(&b),
        ..early
    })
    .unwrap();
    assert_eq!(
        serde_json::to_vec(&r).unwrap(),
        serde_json::to_vec(&other).unwrap()
    );
    let mut p = p;
    p.signal_effective_ms = START;
    p.signal_available_ms = START + 100;
    p.entry_decision_ms = START + 100;
    p.first_fill_effective_ms = START + 350;
    p.first_fill_available_ms = START + 351;
    let r = assess_screen_bar(request(Some(&a), &p, Some(&c), &l)).unwrap();
    assert_eq!(r.unknown, Some(ScreenUnknown::PositionNotKnownAtOpen));
    assert!(r.paths.is_empty());
    p.first_fill_effective_ms = START + 2_000;
    p.first_fill_available_ms = START + 2_001;
    assert!(assess_screen_bar(request(Some(&a), &p, Some(&c), &l)).is_err());
}

#[test]
fn missing_mark_gap_unknown_costs_and_unknown_liquidation_remain_explicit() {
    let p = position(PositionSide::Long);
    let l = ScreenLiquidation::Unknown;
    let mut b = bar("100", "112", "94", "105");
    let r = assess_screen_bar(request(None, &p, None, &l)).unwrap();
    assert_eq!(r.unknown, Some(ScreenUnknown::MissingBar));
    assert!(r.paths.is_empty());
    let r = assess_screen_bar(ScreenBarRequest {
        kind: CandleKind::Contract,
        ..request(Some(&b), &p, None, &l)
    })
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenUnknown::WrongPriceBasis));
    b.start_ms += HOUR;
    b.effective_at_ms += HOUR;
    b.available_at_ms += HOUR;
    let r = assess_screen_bar(ScreenBarRequest {
        as_of_ms: b.available_at_ms,
        ..request(Some(&b), &p, None, &l)
    })
    .unwrap();
    assert_eq!(r.unknown, Some(ScreenUnknown::Gap));
    let b = bar("100", "112", "94", "105");
    let r = assess_screen_bar(request(Some(&b), &p, None, &l)).unwrap();
    assert!(r.ambiguous);
    assert_eq!(r.liquidation_touched, None);
    assert!(r.paths.iter().all(|p| p.cash.is_none()));
    let mut c = costs();
    c.available_at_ms = START + 1;
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert!(r.costs.is_none());
    assert!(r.paths.iter().all(|p| p.cash.is_none()));
    assert!(r.conditional_fee_only_range.is_none());
}

#[test]
fn equality_triggers_and_inside_bar_does_not_create_cash() {
    let p = position(PositionSide::Long);
    let c = costs();
    let l = liq(p.side);
    let b = bar("100", "110", "95", "100");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert!(r.ambiguous);
    let b = bar("100", "109", "96", "100");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    assert!(!r.ambiguous);
    assert!(
        r.paths
            .iter()
            .all(|x| x.trigger.is_none() && x.cash.is_none())
    );
    assert!(r.conditional_fee_only_range.is_none());
}

#[test]
fn unavailable_interval_is_not_a_gap_before_it_closes_and_future_boundary_is_ignored() {
    let p = position(PositionSide::Long);
    let c = costs();
    let future = ScreenLiquidation::Threshold {
        mark_price: d("99"),
        source_ref: "not-yet-known".into(),
        available_at_ms: START + 1,
    };
    let missing = assess_screen_bar(ScreenBarRequest {
        as_of_ms: START + HOUR - 1,
        ..request(None, &p, Some(&c), &future)
    })
    .unwrap();
    assert_eq!(missing.unknown, Some(ScreenUnknown::BarUnavailable));
    let b = bar("100", "111", "94", "105");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &future)).unwrap();
    assert_eq!(r.liquidation, Some(ScreenLiquidation::Unknown));
    assert_eq!(r.liquidation_touched, None);
    assert!(r.conditional_fee_only_range.is_none());
    assert!(!serde_json::to_string(&r).unwrap().contains("not-yet-known"));
}

#[test]
fn coincident_barriers_prioritize_model_liquidation_and_invalid_input_fails_closed() {
    let p = position(PositionSide::Long);
    let c = costs();
    let l = ScreenLiquidation::Threshold {
        mark_price: p.stop,
        source_ref: "boundary-equality".into(),
        available_at_ms: START - 1,
    };
    let b = bar("100", "109", "95", "100");
    let r = assess_screen_bar(request(Some(&b), &p, Some(&c), &l)).unwrap();
    for x in r.paths {
        assert_eq!(x.trigger.unwrap().reason, ScreenTriggerReason::Liquidation);
        assert!(x.cash.is_none());
    }
    let malformed = bar("100", "99", "95", "100");
    assert!(assess_screen_bar(request(Some(&malformed), &p, Some(&c), &l)).is_err());
    let mut bad = p;
    bad.first_fill_effective_ms = bad.entry_decision_ms;
    assert!(assess_screen_bar(request(Some(&b), &bad, Some(&c), &l)).is_err());
    let short = position(PositionSide::Short);
    let incompatible = ScreenLiquidation::NoPositiveLong {
        source_ref: "wrong-side".into(),
        available_at_ms: START - 1,
    };
    assert!(assess_screen_bar(request(Some(&b), &short, Some(&c), &incompatible)).is_err());
}
