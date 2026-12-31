use futures_lab::{
    Candle, CandleInterval, CandleKind, CandleValues, DatasetAvailability, PositionSide,
    TrendDisposition, TrendExposure, TrendInput, create_trend,
};
use rust_decimal::Decimal;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 500_000 * HOUR;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn bar(index: u64, high: &str, low: &str, close: &str) -> Candle {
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
            volume_base: Some(d("1")),
            turnover_quote: Some(d("100")),
        },
        receipt: format!("fixture-{index}"),
    }
}

fn input(candle: &Candle) -> TrendInput<'_> {
    TrendInput {
        symbol: "ETHUSDT",
        kind: CandleKind::Contract,
        interval: CandleInterval::Hour,
        finalized: true,
        candle,
        decision_at_ms: candle.available_at_ms,
        exposure: TrendExposure::Flat,
    }
}

#[test]
fn breakout_excludes_current_bar() {
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    for index in 0..20 {
        let c = bar(index, "101", "99", "100");
        assert_eq!(
            trend.observe(input(&c)).unwrap().disposition,
            TrendDisposition::Warmup
        );
    }
    let c = bar(20, "105", "100", "104");
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.disposition, TrendDisposition::Candidate);
    assert_eq!(r.candidate, Some(PositionSide::Long));
    assert_eq!(r.channel_high, Some(d("101")));
    assert_eq!(r.channel_low, Some(d("99")));
    assert_eq!(r.true_range, Some(d("5")));
    assert_eq!(r.average_true_range, Some(d("2.15")));
    assert_eq!(r.effective_at_ms, c.effective_at_ms);
    assert_eq!(r.available_at_ms, c.available_at_ms);
    assert_eq!(r.decision_at_ms, c.available_at_ms);
}

fn warm() -> futures_lab::TrendSession {
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    for index in 0..20 {
        trend
            .observe(input(&bar(index, "101", "99", "100")))
            .unwrap();
    }
    trend
}

#[test]
fn short_and_true_range_include_previous_close() {
    let mut trend = warm();
    let c = bar(20, "95", "94", "94");
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.candidate, Some(PositionSide::Short));
    assert_eq!(r.true_range, Some(d("6")));
    assert_eq!(r.average_true_range, Some(d("2.2")));
    let next = bar(21, "95", "93", "94");
    let r = trend.observe(input(&next)).unwrap();
    assert_eq!(r.disposition, TrendDisposition::Equality);
    assert_eq!(r.candidate, None);
    assert_eq!(r.channel_low, Some(d("94")));
}

#[test]
fn strict_equality_and_inside_channel_do_not_enter() {
    for close in ["99", "101", "100"] {
        let mut trend = warm();
        let c = bar(20, "101", "99", close);
        let r = trend.observe(input(&c)).unwrap();
        assert_eq!(
            r.disposition,
            if close == "100" {
                TrendDisposition::InsideChannel
            } else {
                TrendDisposition::Equality
            }
        );
        assert_eq!(r.candidate, None);
        assert_eq!(r.breakout, None);
    }
}

#[test]
fn zero_a_and_gap_require_fresh_window() {
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    for index in 0..=20 {
        let r = trend
            .observe(input(&bar(index, "100", "100", "100")))
            .unwrap();
        if index == 20 {
            assert_eq!(r.true_range, Some(d("0")));
            assert_eq!(r.average_true_range, Some(d("0")));
            assert_eq!(r.disposition, TrendDisposition::ZeroVolatility);
            assert_eq!(r.candidate, None);
        }
    }
    let r = trend.observe(input(&bar(23, "101", "99", "100"))).unwrap();
    assert_eq!(r.disposition, TrendDisposition::Gap);
    assert_eq!(r.missing_hours, 2);
    assert_eq!(r.consecutive_bars, 1);
    assert_eq!(r.true_range, None);
    let late = bar(21, "102", "98", "100");
    let mut delayed = input(&late);
    delayed.decision_at_ms = BASE + 24 * HOUR + 200;
    assert_eq!(
        trend.observe(delayed).unwrap().disposition,
        TrendDisposition::Late
    );
    for index in 24..43 {
        let r = trend
            .observe(input(&bar(index, "101", "99", "100")))
            .unwrap();
        assert_eq!(r.disposition, TrendDisposition::Warmup, "{index}");
        assert_eq!(r.average_true_range, None);
    }
    let r = trend.observe(input(&bar(43, "105", "99", "104"))).unwrap();
    assert_eq!(r.consecutive_bars, 21);
    assert_eq!(r.candidate, Some(PositionSide::Long));
}

#[test]
fn duplicate_closed_bar_never_emits_another_candidate() {
    let mut trend = warm();
    let mut c = bar(20, "105", "100", "104");
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.candidate, Some(PositionSide::Long));
    c.receipt = "duplicate-different-receipt".into();
    c.available_at_ms += 10;
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.disposition, TrendDisposition::Duplicate);
    assert_eq!(r.candidate, None);
    assert_eq!(r.consecutive_bars, 21);
    let following = bar(21, "105", "100", "104");
    let r = trend.observe(input(&following)).unwrap();
    assert_eq!(r.consecutive_bars, 22);
    assert_eq!(r.channel_high, Some(d("105")));
    assert_eq!(r.disposition, TrendDisposition::InsideChannel);
}

#[test]
fn conflict_latches_and_never_rewrites_prior_decisions() {
    let mut trend = warm();
    let c = bar(20, "105", "100", "104");
    let report = trend.observe(input(&c)).unwrap();
    let before = serde_json::to_string(&report).unwrap();
    let mut conflicting = bar(19, "110", "99", "100");
    conflicting.available_at_ms = c.available_at_ms + 1;
    let r = trend.observe(input(&conflicting)).unwrap();
    assert_eq!(r.disposition, TrendDisposition::Conflict);
    assert_eq!(r.consecutive_bars, 21);
    let r = trend.observe(input(&bar(21, "110", "100", "109"))).unwrap();
    assert_eq!(r.disposition, TrendDisposition::ConflictBlocked);
    assert_eq!(r.candidate, None);
    assert_eq!(serde_json::to_string(&report).unwrap(), before);
}

#[test]
fn unconfirmed_future_and_wrong_market_do_not_warm() {
    let mut trend = warm();
    let mut c = bar(20, "105", "100", "104");
    c.available_at_ms = c.effective_at_ms - 1;
    let mut i = input(&c);
    assert!(matches!(
        trend.observe(i),
        Err(futures_lab::Error::TrendClock)
    ));
    i = input(&c);
    i.finalized = false;
    assert_eq!(
        trend.observe(i).unwrap().disposition,
        TrendDisposition::Unconfirmed
    );
    c.available_at_ms += 101;
    let mut i = input(&c);
    i.decision_at_ms -= 1;
    assert!(matches!(
        trend.observe(i),
        Err(futures_lab::Error::TrendClock)
    ));
    let mut i = input(&c);
    i.symbol = "BTCUSDT";
    assert!(matches!(
        trend.observe(i),
        Err(futures_lab::Error::InvalidTrendCandle)
    ));
    let mut i = input(&c);
    i.kind = CandleKind::Mark;
    assert!(matches!(
        trend.observe(i),
        Err(futures_lab::Error::InvalidTrendCandle)
    ));
    let mut i = input(&c);
    i.interval = CandleInterval::Minute;
    assert!(matches!(
        trend.observe(i),
        Err(futures_lab::Error::InvalidTrendCandle)
    ));
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.consecutive_bars, 21);
    assert_eq!(r.candidate, Some(PositionSide::Long));
}

#[test]
fn candidate_deadline_and_exposure_are_independent_of_breakout() {
    for exposure in [
        TrendExposure::Position,
        TrendExposure::Pending,
        TrendExposure::Unknown,
    ] {
        let mut trend = warm();
        let c = bar(20, "105", "100", "104");
        let mut i = input(&c);
        i.exposure = exposure;
        let r = trend.observe(i).unwrap();
        assert_eq!(r.breakout, Some(PositionSide::Long));
        assert_eq!(r.candidate, None);
        assert_eq!(r.disposition, TrendDisposition::ExposureBlocked);
    }
    for (offset, disposition) in [
        (1999, TrendDisposition::Candidate),
        (2000, TrendDisposition::Expired),
        (4000, TrendDisposition::Expired),
    ] {
        let mut trend = warm();
        let c = bar(20, "105", "100", "104");
        let mut i = input(&c);
        i.decision_at_ms = c.effective_at_ms + offset;
        let r = trend.observe(i).unwrap();
        assert_eq!(r.disposition, disposition);
        assert_eq!(r.breakout, Some(PositionSide::Long));
        assert_eq!(r.entry_deadline_ms, c.effective_at_ms + 2000);
        assert_eq!(r.available_at_ms, c.available_at_ms);
    }
}

#[test]
fn rest_receipt_cannot_be_backdated_into_entry_window() {
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::RestReceipt).unwrap();
    let receipt = BASE + 100 * HOUR;
    for index in 0..20 {
        let mut c = bar(index, "101", "99", "100");
        c.available_at_ms = receipt;
        trend.observe(input(&c)).unwrap();
    }
    let mut c = bar(20, "105", "100", "104");
    c.available_at_ms = receipt;
    let r = trend.observe(input(&c)).unwrap();
    assert_eq!(r.availability_model, DatasetAvailability::RestReceipt);
    assert_eq!(r.breakout, Some(PositionSide::Long));
    assert_eq!(r.disposition, TrendDisposition::Expired);
    assert_eq!(r.candidate, None);
    assert_eq!(r.decision_at_ms, receipt);
}

#[test]
fn regime_uses_exactly_previous_720_ratios_and_24_hour_close() {
    use futures_lab::{TrendDirection, TrendRegime, TrendVolatility};
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    for index in 0..740 {
        let r = trend
            .observe(input(&bar(index, "101", "99", "100")))
            .unwrap();
        assert_eq!(r.regime, TrendRegime::Unknown, "{index}");
    }
    let r = trend.observe(input(&bar(740, "101", "99", "100"))).unwrap();
    assert_eq!(
        r.regime,
        TrendRegime::Known {
            direction: TrendDirection::Flat,
            volatility: TrendVolatility::Normal,
            ratio: d("0.02"),
            previous_p75: d("0.02"),
        }
    );
    let r = trend.observe(input(&bar(741, "110", "98", "109"))).unwrap();
    assert_eq!(r.candidate, Some(PositionSide::Long));
    match r.regime {
        TrendRegime::Known {
            direction,
            volatility,
            previous_p75,
            ratio,
        } => {
            assert_eq!(direction, TrendDirection::Rising);
            assert_eq!(volatility, TrendVolatility::High);
            assert_eq!(previous_p75, d("0.02"));
            assert!(ratio > previous_p75);
        }
        _ => panic!("missing regime"),
    }
    let r = trend.observe(input(&bar(743, "101", "99", "100"))).unwrap();
    assert_eq!(r.regime, TrendRegime::Unknown);
    assert_eq!(r.disposition, TrendDisposition::Gap);
}

#[test]
fn current_ratio_is_not_part_of_previous_quantile() {
    use futures_lab::TrendRegime;
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    // Exactly 540 previous ratios of .02; 180 higher. Replacing the oldest .02
    // with the current high observation would change the nearest-rank p75.
    for index in 0..560 {
        trend
            .observe(input(&bar(index, "101", "99", "100")))
            .unwrap();
    }
    for index in 560..740 {
        trend
            .observe(input(&bar(index, "105", "95", "100")))
            .unwrap();
    }
    let r = trend.observe(input(&bar(740, "105", "95", "100"))).unwrap();
    match r.regime {
        TrendRegime::Known { previous_p75, .. } => assert_eq!(previous_p75, d("0.02")),
        _ => panic!("missing regime"),
    }
}

#[test]
fn future_suffix_cannot_change_report_prefix_and_instrument_states_are_separate() {
    let run = |last: &str| {
        let mut trend = warm();
        let r = trend.observe(input(&bar(20, "105", "100", "104"))).unwrap();
        let prefix = serde_json::to_vec(&r).unwrap();
        trend.observe(input(&bar(21, "200", "90", last))).unwrap();
        prefix
    };
    assert_eq!(run("199"), run("90"));
    let mut btc = create_trend("BTCUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    let c = bar(20, "105", "100", "104");
    let mut i = input(&c);
    i.symbol = "BTCUSDT";
    assert_eq!(btc.observe(i).unwrap().consecutive_bars, 1);
}

#[test]
fn rejects_broken_ohlc_and_nonmonotonic_decision_without_mutation() {
    let mut trend = warm();
    let mut invalid = bar(20, "101", "99", "105");
    assert!(matches!(
        trend.observe(input(&invalid)),
        Err(futures_lab::Error::InvalidTrendCandle)
    ));
    invalid.values.high = d("105");
    let r = trend.observe(input(&invalid)).unwrap();
    assert_eq!(r.consecutive_bars, 21);
    let previous = bar(19, "101", "99", "100");
    assert!(matches!(
        trend.observe(input(&previous)),
        Err(futures_lab::Error::TrendClock)
    ));
    let r = trend.observe(input(&bar(21, "107", "99", "106"))).unwrap();
    assert_eq!(r.consecutive_bars, 22);
    assert_eq!(r.candidate, Some(PositionSide::Long));
}

#[test]
fn arithmetic_loss_does_not_consume_hour() {
    let mut trend = warm();
    let mut huge = bar(20, "101", "99", "100");
    huge.values.high = Decimal::MAX;
    huge.values.low = d("0.0000000000000000000000000001");
    assert!(matches!(
        trend.observe(input(&huge)),
        Err(futures_lab::Error::Arithmetic)
    ));
    let r = trend.observe(input(&bar(20, "105", "100", "104"))).unwrap();
    assert_eq!(r.consecutive_bars, 21);
    assert_eq!(r.candidate, Some(PositionSide::Long));
}

#[test]
fn regime_direction_compares_close_24_hours_before_not_previous_close() {
    use futures_lab::{TrendDirection, TrendRegime};
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    for index in 0..740 {
        let c = if index == 716 {
            bar(index, "112", "99", "110")
        } else {
            bar(index, "101", "99", "100")
        };
        trend.observe(input(&c)).unwrap();
    }
    let r = trend.observe(input(&bar(740, "103", "99", "102"))).unwrap();
    match r.regime {
        TrendRegime::Known { direction, .. } => assert_eq!(direction, TrendDirection::Falling),
        _ => panic!("missing regime"),
    }
    assert_eq!(r.breakout, Some(PositionSide::Long));
}

#[test]
fn stop_and_channel_produce_one_exit() {
    use futures_lab::{
        ExitReason, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
        Reconciliation, ReconciliationKind, create_protection,
    };
    let mut trend = warm();
    let entry = trend.observe(input(&bar(20, "105", "100", "104"))).unwrap();
    let mut protection = create_protection(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        d("0.25"),
        500,
    )
    .unwrap();
    let entry_at = entry.decision_at_ms;
    let price = |value, time| PriceEvidence {
        symbol: "ETHUSDT",
        price: d(value),
        effective_at_ms: time,
        available_at_ms: time,
        receipt: "synthetic-price",
    };
    let observed = protection
        .apply(ProtectionEvent::Observe(ProtectionObservation {
            now_ms: entry_at,
            bar: Some(&entry),
            best_ask: Some(price("104.1", entry_at)),
            best_bid: None,
            mark: Some(price("104", entry_at)),
            possible_liquidation: false,
            emergency_reduction: false,
        }))
        .unwrap();
    assert_eq!(observed.action, Some(ProtectionAction::PrepareEntry));
    assert_eq!(observed.stop, Some(d("99.75")));
    protection
        .apply(ProtectionEvent::Reconcile(Reconciliation {
            signal_ms: entry.effective_at_ms,
            action_id: observed.action_id.unwrap(),
            kind: ReconciliationKind::Opened,
            effective_at_ms: entry_at + 1,
            available_at_ms: entry_at + 2,
            remaining: Decimal::ONE,
        }))
        .unwrap();
    let exit_bar = bar(21, "100", "97", "98");
    let mut i = input(&exit_bar);
    i.exposure = TrendExposure::Position;
    let result = trend.observe(i).unwrap();
    let risk = ProtectionObservation {
        now_ms: result.decision_at_ms,
        bar: Some(&result),
        best_ask: None,
        best_bid: None,
        mark: Some(price("98", result.decision_at_ms)),
        possible_liquidation: false,
        emergency_reduction: false,
    };
    let report = protection.apply(ProtectionEvent::Observe(risk)).unwrap();
    assert_eq!(report.reasons, vec![ExitReason::Stop, ExitReason::Channel]);
    assert_eq!(
        report.action,
        Some(ProtectionAction::Reduce(ExitReason::Stop))
    );
    assert_eq!(report.remaining, Decimal::ONE);
    let repeated = protection.apply(ProtectionEvent::Observe(risk)).unwrap();
    assert_eq!(repeated.action, None);
}

mod protection_cases {
    use super::*;
    use futures_lab::{
        Error, ExitReason, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
        ProtectionPhase, ProtectionReport, ProtectionSession, ProtectionSkip, Reconciliation,
        ReconciliationKind, TrendReport, TrendSession, create_protection,
    };

    fn price(value: &str, time: u64) -> PriceEvidence<'static> {
        PriceEvidence {
            symbol: "ETHUSDT",
            price: d(value),
            effective_at_ms: time,
            available_at_ms: time,
            receipt: "fixture",
        }
    }

    fn observe<'a>(
        now: u64,
        mark: Option<&str>,
        bar: Option<&'a TrendReport>,
    ) -> ProtectionObservation<'a> {
        ProtectionObservation {
            now_ms: now,
            bar,
            best_ask: None,
            best_bid: None,
            mark: mark.map(|m| price(m, now)),
            possible_liquidation: false,
            emergency_reduction: false,
        }
    }

    fn session() -> ProtectionSession {
        create_protection(
            "ETHUSDT",
            DatasetAvailability::SyntheticFixture,
            d("0.25"),
            500,
        )
        .unwrap()
    }

    fn entry(side: PositionSide) -> (TrendSession, TrendReport) {
        let mut trend = warm();
        let c = match side {
            PositionSide::Long => bar(20, "105", "100", "104"),
            PositionSide::Short => bar(20, "95", "94", "94"),
        };
        let report = trend.observe(input(&c)).unwrap();
        assert_eq!(report.candidate, Some(side));
        (trend, report)
    }

    fn entry_observation(report: &TrendReport) -> ProtectionObservation<'_> {
        let mut obs = observe(report.decision_at_ms, Some("100"), Some(report));
        obs.best_ask = Some(price("104.1", report.available_at_ms));
        obs.best_bid = Some(price("94.12", report.available_at_ms));
        if report.candidate == Some(PositionSide::Short) {
            obs.mark = Some(price("94", report.decision_at_ms));
        }
        obs
    }

    fn opened(
        side: PositionSide,
    ) -> (
        TrendSession,
        TrendReport,
        ProtectionSession,
        ProtectionReport,
    ) {
        let (trend, e) = entry(side);
        let mut state = session();
        let pending = state
            .apply(ProtectionEvent::Observe(entry_observation(&e)))
            .unwrap();
        assert_eq!(pending.action, Some(ProtectionAction::PrepareEntry));
        let opened = state
            .apply(ProtectionEvent::Reconcile(Reconciliation {
                signal_ms: e.effective_at_ms,
                action_id: pending.action_id.unwrap(),
                kind: ReconciliationKind::Opened,
                effective_at_ms: e.decision_at_ms + 1,
                available_at_ms: e.decision_at_ms + 2,
                remaining: Decimal::ONE,
            }))
            .unwrap();
        assert_eq!(opened.phase, ProtectionPhase::Open);
        (trend, e, state, opened)
    }

    fn reduce(report: &ProtectionReport, at: u64, remaining: &str) -> Reconciliation {
        Reconciliation {
            signal_ms: report.signal_ms.unwrap(),
            action_id: report.action_id.unwrap(),
            kind: ReconciliationKind::Reduced,
            effective_at_ms: at,
            available_at_ms: at,
            remaining: d(remaining),
        }
    }

    #[test]
    fn short_uses_bid_rounds_up_and_stays_fixed() {
        let (mut trend, _, mut state, open) = opened(PositionSide::Short);
        assert_eq!(open.reference_price, Some(d("94.12")));
        assert_eq!(open.stop, Some(d("98.75")));
        let c = bar(21, "101", "90", "95");
        let mut i = input(&c);
        i.exposure = TrendExposure::Position;
        let next = trend.observe(i).unwrap();
        let mut o = observe(next.decision_at_ms, Some("98.74"), Some(&next));
        o.best_bid = Some(price("150", o.now_ms));
        let r = state.apply(ProtectionEvent::Observe(o)).unwrap();
        assert_eq!(r.stop, open.stop);
        assert_eq!(r.action, None);
        let r = state
            .apply(ProtectionEvent::Observe(observe(
                o.now_ms + 1,
                Some("98.75"),
                None,
            )))
            .unwrap();
        assert_eq!(r.action, Some(ProtectionAction::Reduce(ExitReason::Stop)));
        assert_eq!(r.stop, open.stop);
    }

    #[test]
    fn pending_crossed_mark_cancels_and_late_confirmed_fill_remains_protected() {
        let (_, e) = entry(PositionSide::Long);
        let mut state = session();
        let p = state
            .apply(ProtectionEvent::Observe(entry_observation(&e)))
            .unwrap();
        let cancel_at = e.decision_at_ms + 10;
        let c = state
            .apply(ProtectionEvent::Observe(observe(
                cancel_at,
                Some("99.75"),
                None,
            )))
            .unwrap();
        assert_eq!(
            c.action,
            Some(ProtectionAction::CancelEntry(ExitReason::Stop))
        );
        assert_eq!(c.phase, ProtectionPhase::Cancelling);
        let again = state
            .apply(ProtectionEvent::Observe(observe(cancel_at + 1, None, None)))
            .unwrap();
        assert_eq!(again.action, None);
        assert_eq!(again.reasons, vec![ExitReason::Stop]);
        let mut fill = Reconciliation {
            signal_ms: e.effective_at_ms,
            action_id: p.action_id.unwrap(),
            kind: ReconciliationKind::Opened,
            effective_at_ms: cancel_at,
            available_at_ms: cancel_at + 2,
            remaining: d("0.4"),
        };
        assert!(matches!(
            state.apply(ProtectionEvent::Reconcile(fill)),
            Err(Error::InvalidProtection)
        ));
        fill.effective_at_ms = cancel_at - 1;
        let late = state.apply(ProtectionEvent::Reconcile(fill)).unwrap();
        assert_eq!(late.remaining, d("0.4"));
        assert_eq!(late.stop, p.stop);
        assert_eq!(
            late.action,
            Some(ProtectionAction::Reduce(ExitReason::Stop))
        );
        assert!(late.action_id.unwrap() > c.action_id.unwrap());
        assert_eq!(late.first_fill_ms, Some(cancel_at - 1));
    }

    #[test]
    fn entry_deadline_expires_at_exact_millisecond_and_does_not_invent_fill() {
        let (_, e) = entry(PositionSide::Long);
        let mut state = session();
        let p = state
            .apply(ProtectionEvent::Observe(entry_observation(&e)))
            .unwrap();
        let at = e.entry_deadline_ms;
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(observe(at - 1, None, None)))
                .unwrap()
                .action,
            None
        );
        let c = state
            .apply(ProtectionEvent::Observe(observe(at, None, None)))
            .unwrap();
        assert_eq!(c.phase, ProtectionPhase::Cancelling);
        assert_eq!(
            c.action,
            Some(ProtectionAction::CancelEntry(ExitReason::EntryExpired))
        );
        assert_eq!(c.remaining, Decimal::ZERO);
        assert!(
            state
                .apply(ProtectionEvent::Reconcile(Reconciliation {
                    signal_ms: e.effective_at_ms,
                    action_id: p.action_id.unwrap(),
                    kind: ReconciliationKind::Opened,
                    effective_at_ms: at,
                    available_at_ms: at + 1,
                    remaining: Decimal::ONE,
                }))
                .is_err()
        );
        let cancelled = state
            .apply(ProtectionEvent::Reconcile(Reconciliation {
                signal_ms: e.effective_at_ms,
                action_id: c.action_id.unwrap(),
                kind: ReconciliationKind::Cancelled,
                effective_at_ms: at + 1,
                available_at_ms: at + 1,
                remaining: Decimal::ZERO,
            }))
            .unwrap();
        assert_eq!(cancelled.phase, ProtectionPhase::Flat);
        let repeated = state
            .apply(ProtectionEvent::Observe(observe(at + 1, None, Some(&e))))
            .unwrap();
        assert_eq!(repeated.action, None);
    }

    #[test]
    fn reference_and_mark_must_be_known_at_the_relevant_times() {
        let (_, e) = entry(PositionSide::Long);
        let at = e.decision_at_ms;
        for (reference, market, now, reason) in [
            (
                Some(price("104.1", at + 1)),
                Some(price("104", at + 1)),
                at + 1,
                ProtectionSkip::ReferenceUnavailable,
            ),
            (
                Some(price("104.1", at - 501)),
                Some(price("104", at)),
                at,
                ProtectionSkip::ReferenceUnavailable,
            ),
            (
                Some(price("104.1", at)),
                Some(price("104", at - 501)),
                at,
                ProtectionSkip::MarkUnavailable,
            ),
            (
                Some(price("104.1", at)),
                Some(price("99.75", at)),
                at,
                ProtectionSkip::StopCrossed,
            ),
            (
                Some(price("4.4", at)),
                Some(price("4.4", at)),
                at,
                ProtectionSkip::NonpositiveStop,
            ),
            (
                Some(price("104.1", at)),
                Some(price("104", e.entry_deadline_ms)),
                e.entry_deadline_ms,
                ProtectionSkip::EntryExpired,
            ),
        ] {
            let mut state = session();
            let mut o = observe(now, None, Some(&e));
            o.best_ask = reference;
            o.mark = market;
            let r = state.apply(ProtectionEvent::Observe(o)).unwrap();
            assert_eq!(r.skip, Some(reason));
            assert_eq!(r.phase, ProtectionPhase::Flat);
            assert_eq!(r.action, None);
            let mut later = entry_observation(&e);
            later.now_ms = now + 1;
            later.mark = Some(price("104", now + 1));
            assert_eq!(
                state.apply(ProtectionEvent::Observe(later)).unwrap().action,
                None
            );
        }
        let mut state = session();
        let mut future = entry_observation(&e);
        future.mark = Some(price("104", at + 1));
        assert!(matches!(
            state.apply(ProtectionEvent::Observe(future)),
            Err(Error::InvalidProtection)
        ));
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(entry_observation(&e)))
                .unwrap()
                .action,
            Some(ProtectionAction::PrepareEntry)
        );
    }

    #[test]
    fn gap_does_not_remove_stop_and_ten_hour_exit_recovers_before_entry_warmup() {
        let (mut trend, _, mut state, open) = opened(PositionSide::Long);
        let mut gap_report = None;
        for index in 22..32 {
            let c = bar(index, "104", "101", "103");
            let mut i = input(&c);
            i.exposure = TrendExposure::Position;
            let b = trend.observe(i).unwrap();
            assert_eq!(b.exit_channel_low, None);
            let r = state
                .apply(ProtectionEvent::Observe(observe(
                    b.decision_at_ms,
                    Some("103"),
                    Some(&b),
                )))
                .unwrap();
            assert_eq!(r.action, None);
            assert_eq!(r.stop, open.stop);
            if index == 22 {
                gap_report = Some(b);
            }
        }
        assert_eq!(gap_report.unwrap().disposition, TrendDisposition::Gap);
        let c = bar(32, "102", "100", "100");
        let mut i = input(&c);
        i.exposure = TrendExposure::Position;
        let b = trend.observe(i).unwrap();
        assert_eq!(b.average_true_range, None);
        assert_eq!(b.exit_channel_low, Some(d("101")));
        let r = state
            .apply(ProtectionEvent::Observe(observe(
                b.decision_at_ms,
                Some("100"),
                Some(&b),
            )))
            .unwrap();
        assert_eq!(
            r.action,
            Some(ProtectionAction::Reduce(ExitReason::Channel))
        );

        let (mut trend, _, mut state, open) = opened(PositionSide::Long);
        let c = bar(22, "105", "100", "102");
        let b = trend.observe(input(&c)).unwrap();
        let mut o = observe(b.decision_at_ms, None, Some(&b));
        o.mark = Some(price("98", o.now_ms - 501));
        assert_eq!(
            state.apply(ProtectionEvent::Observe(o)).unwrap().action,
            None
        );
        let mark = state
            .apply(ProtectionEvent::Observe(observe(
                o.now_ms + 1,
                Some("99.75"),
                None,
            )))
            .unwrap();
        assert_eq!(mark.stop, open.stop);
        assert_eq!(
            mark.action,
            Some(ProtectionAction::Reduce(ExitReason::Stop))
        );
    }

    #[test]
    fn priority_is_liquidation_emergency_stop_holding_then_channel() {
        let (mut trend, _, mut state, open) = opened(PositionSide::Long);
        for index in 21..188 {
            let c = bar(index, "104", "101", "103");
            let mut i = input(&c);
            i.exposure = TrendExposure::Position;
            let b = trend.observe(i).unwrap();
            assert_eq!(
                state
                    .apply(ProtectionEvent::Observe(observe(
                        b.decision_at_ms,
                        Some("103"),
                        Some(&b)
                    )))
                    .unwrap()
                    .action,
                None
            );
        }
        let c = bar(188, "102", "98", "98");
        let b = trend.observe(input(&c)).unwrap();
        let at = open.first_fill_ms.unwrap() + 168 * HOUR;
        assert_eq!(at, b.decision_at_ms + 1);
        let mut o = observe(at, Some("98"), Some(&b));
        o.possible_liquidation = true;
        o.emergency_reduction = true;
        let r = state.apply(ProtectionEvent::Observe(o)).unwrap();
        assert_eq!(
            r.reasons,
            vec![
                ExitReason::Liquidation,
                ExitReason::Emergency,
                ExitReason::Stop,
                ExitReason::HoldingLimit,
                ExitReason::Channel
            ]
        );
        assert_eq!(
            r.action,
            Some(ProtectionAction::Reduce(ExitReason::Liquidation))
        );
        assert!(r.version_blocked);
        state
            .apply(ProtectionEvent::Reconcile(reduce(&r, at + 1, "0")))
            .unwrap();
        let new_bar = bar(189, "110", "102", "109");
        let n = trend.observe(input(&new_bar)).unwrap();
        let r = state
            .apply(ProtectionEvent::Observe(entry_observation(&n)))
            .unwrap();
        assert_eq!(r.skip, Some(ProtectionSkip::RiskBlocked));
        assert_eq!(r.action, None);
    }

    #[test]
    fn holding_limit_starts_at_first_execution_not_candidate_or_receipt() {
        let (_, _, mut state, open) = opened(PositionSide::Long);
        let at = open.first_fill_ms.unwrap() + 168 * HOUR;
        let before = state
            .apply(ProtectionEvent::Observe(observe(at - 1, None, None)))
            .unwrap();
        assert_eq!(before.action, None);
        let timed = state
            .apply(ProtectionEvent::Observe(observe(at, None, None)))
            .unwrap();
        assert_eq!(
            timed.action,
            Some(ProtectionAction::Reduce(ExitReason::HoldingLimit))
        );
    }

    #[test]
    fn partial_exit_retries_only_after_reconciliation_and_reentry_waits_for_new_bar() {
        let (mut trend, entry, mut state, open) = opened(PositionSide::Long);
        let at = open.first_fill_ms.unwrap() + 10;
        let first = state
            .apply(ProtectionEvent::Observe(observe(at, Some("98"), None)))
            .unwrap();
        assert_eq!(
            first.action,
            Some(ProtectionAction::Reduce(ExitReason::Stop))
        );
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(observe(at + 1, Some("97"), None)))
                .unwrap()
                .action,
            None
        );
        let partial = reduce(&first, at + 2, "0.4");
        let r = state.apply(ProtectionEvent::Reconcile(partial)).unwrap();
        assert_eq!(r.remaining, d("0.4"));
        assert_eq!(r.stop, open.stop);
        assert_eq!(
            state
                .apply(ProtectionEvent::Reconcile(partial))
                .unwrap()
                .action,
            None
        );
        let retry = state
            .apply(ProtectionEvent::Observe(observe(at + 3, Some("105"), None)))
            .unwrap();
        assert_eq!(retry.action, first.action);
        assert_ne!(retry.action_id, first.action_id);
        assert_eq!(retry.remaining, d("0.4"));
        assert!(
            state
                .apply(ProtectionEvent::Reconcile(reduce(&first, at + 4, "0")))
                .is_err()
        );
        assert!(
            state
                .apply(ProtectionEvent::Reconcile(reduce(&retry, at + 4, "0.5")))
                .is_err()
        );
        let missed = state
            .apply(ProtectionEvent::Reconcile(reduce(&retry, at + 4, "0.4")))
            .unwrap();
        assert_eq!(missed.remaining, d("0.4"));
        let final_attempt = state
            .apply(ProtectionEvent::Observe(observe(
                at + 5,
                None,
                Some(&entry),
            )))
            .unwrap();
        assert_eq!(final_attempt.action, first.action);
        assert_ne!(final_attempt.action_id, retry.action_id);
        let closed = state
            .apply(ProtectionEvent::Reconcile(reduce(
                &final_attempt,
                at + 6,
                "0",
            )))
            .unwrap();
        assert_eq!(closed.phase, ProtectionPhase::Flat);
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(observe(
                    at + 7,
                    Some("105"),
                    Some(&entry)
                )))
                .unwrap()
                .action,
            None
        );
        let c = bar(21, "109", "105", "108");
        let n = trend.observe(input(&c)).unwrap();
        let mut o = entry_observation(&n);
        o.best_ask = Some(price("108.1", n.available_at_ms));
        o.mark = Some(price("108", n.decision_at_ms));
        let next = state.apply(ProtectionEvent::Observe(o)).unwrap();
        assert_eq!(next.action, Some(ProtectionAction::PrepareEntry));
        assert_eq!(next.signal_ms, Some(n.effective_at_ms));
    }

    #[test]
    fn short_channel_equality_is_not_exit_and_current_bar_is_excluded() {
        let (mut trend, _, mut state, _) = opened(PositionSide::Short);
        let c = bar(21, "103", "98", "101");
        let r = trend.observe(input(&c)).unwrap();
        assert_eq!(r.exit_channel_high, Some(d("101")));
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(observe(
                    r.decision_at_ms,
                    None,
                    Some(&r)
                )))
                .unwrap()
                .action,
            None
        );
        let c = bar(22, "105", "102", "104");
        let r = trend.observe(input(&c)).unwrap();
        assert_eq!(r.exit_channel_high, Some(d("103")));
        assert_eq!(
            state
                .apply(ProtectionEvent::Observe(observe(
                    r.decision_at_ms,
                    None,
                    Some(&r)
                )))
                .unwrap()
                .action,
            Some(ProtectionAction::Reduce(ExitReason::Channel))
        );
    }

    #[test]
    fn unconfirmed_bar_does_not_interrupt_independent_mark_protection() {
        let (mut trend, _, mut state, _) = opened(PositionSide::Long);
        let mut c = bar(21, "104", "100", "103");
        c.effective_at_ms = c.start_ms + 10;
        c.available_at_ms = c.start_ms + 200;
        let mut i = input(&c);
        i.finalized = false;
        let b = trend.observe(i).unwrap();
        let r = state
            .apply(ProtectionEvent::Observe(observe(
                b.decision_at_ms,
                Some("99.75"),
                Some(&b),
            )))
            .unwrap();
        assert_eq!(r.action, Some(ProtectionAction::Reduce(ExitReason::Stop)));
        assert_eq!(r.channel_bar_ms, None);
    }
}

#[test]
fn one_virtual_lot_reconciles_with_ledger_and_margin() {
    use futures_lab::{
        EvidenceKind, ExitReason, FeeRates, LedgerEvent, LedgerSpec, MarginMode, MarginRequest,
        MarginStatus, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
        ProtectionPhase, Reconciliation, ReconciliationKind, RiskSchedule, RiskTier, TermVersion,
        TradingTerms, assess_margin, create_ledger, create_protection, open_ledger,
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("virtual.ndjson");
    let mut ledger = create_ledger(
        &path,
        LedgerSpec {
            run_id: "T13-test".into(),
            account_id: "virtual".into(),
            symbol: "ETHUSDT".into(),
            initial_balance: d("1000"),
        },
    )
    .unwrap();
    let mut trend = warm();
    let e = trend.observe(input(&bar(20, "105", "100", "104"))).unwrap();
    let at = e.decision_at_ms;
    let price = |value, time| PriceEvidence {
        symbol: "ETHUSDT",
        price: d(value),
        effective_at_ms: time,
        available_at_ms: time,
        receipt: "fixture",
    };
    let mut protection = create_protection(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        d("0.25"),
        500,
    )
    .unwrap();
    let planned = protection
        .apply(ProtectionEvent::Observe(ProtectionObservation {
            now_ms: at,
            bar: Some(&e),
            best_ask: Some(price("104.1", at)),
            best_bid: None,
            mark: Some(price("104", at)),
            possible_liquidation: false,
            emergency_reduction: false,
        }))
        .unwrap();
    assert_eq!(planned.action, Some(ProtectionAction::PrepareEntry));
    assert_eq!(ledger.view().open_quantity, Decimal::ZERO);
    let intent = format!("fixture-{}", planned.action_id.unwrap());
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: 1,
            intent_id: intent.clone(),
            fill_id: "open".into(),
            side: PositionSide::Long,
            quantity: Decimal::ONE,
            price: d("104.25"),
            fee_rate: d("0.00055"),
            collateral: d("104.25"),
            close_reserve: Decimal::ZERO,
            effective_at_ms: at + 1,
            available_at_ms: at + 2,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: 1,
            intent_id: intent,
            available_at_ms: at + 3,
        })
        .unwrap();
    let opened = protection
        .apply(ProtectionEvent::Reconcile(Reconciliation {
            signal_ms: e.effective_at_ms,
            action_id: planned.action_id.unwrap(),
            kind: ReconciliationKind::Opened,
            effective_at_ms: at + 1,
            available_at_ms: at + 3,
            remaining: ledger.view().open_quantity,
        }))
        .unwrap();
    assert_eq!(opened.remaining, Decimal::ONE);
    assert_eq!(opened.stop, planned.stop);
    assert!(!ledger.view().opening);
    ledger
        .apply(LedgerEvent::Mark {
            position_epoch: 1,
            mark_id: "mark".into(),
            price: d("98"),
            effective_at_ms: at + 4,
            available_at_ms: at + 4,
        })
        .unwrap();
    let mut terms = TradingTerms::new("ETHUSDT").unwrap();
    terms
        .append_tier(TermVersion {
            revision: 1,
            effective_from_ms: at - 1000,
            effective_until_ms: at + 1000,
            available_at_ms: at - 1000,
            source_ref: "synthetic-tier".into(),
            evidence: EvidenceKind::Scenario,
            value: RiskSchedule {
                tiers: vec![RiskTier {
                    id: 1,
                    symbol: "ETHUSDT".into(),
                    limit_notional: d("100000"),
                    maintenance_margin_percent: d("0.5"),
                    initial_margin_percent: d("2"),
                    lowest: true,
                    max_leverage: d("50"),
                    maintenance_margin_deduction: Decimal::ZERO,
                }],
            },
        })
        .unwrap();
    terms
        .append_fee(TermVersion {
            revision: 1,
            effective_from_ms: at - 1000,
            effective_until_ms: at + 1000,
            available_at_ms: at - 1000,
            source_ref: "synthetic-fee".into(),
            evidence: EvidenceKind::Scenario,
            value: FeeRates {
                maker_rate: Decimal::ZERO,
                taker_rate: d("0.00055"),
            },
        })
        .unwrap();
    let margin = assess_margin(MarginRequest {
        mode: MarginMode::IsolatedUta20250902,
        symbol: "ETHUSDT",
        view: ledger.view(),
        terms: &terms,
        leverage: Decimal::ONE,
        tick_size: d("0.25"),
        last_price: Some(d("105")),
        as_of_ms: at + 4,
        max_mark_age_ms: 500,
    })
    .unwrap();
    assert_eq!(margin.status, MarginStatus::WithinModel);
    let exit = protection
        .apply(ProtectionEvent::Observe(ProtectionObservation {
            now_ms: at + 4,
            bar: None,
            best_ask: None,
            best_bid: None,
            mark: Some(price("98", at + 4)),
            possible_liquidation: margin.liquidation_triggered,
            emergency_reduction: margin.status != MarginStatus::WithinModel,
        }))
        .unwrap();
    assert_eq!(
        exit.action,
        Some(ProtectionAction::Reduce(ExitReason::Stop))
    );
    assert_eq!(ledger.view().open_quantity, Decimal::ONE);
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: 1,
            intent_id: format!("fixture-{}", exit.action_id.unwrap()),
            fill_id: "close".into(),
            quantity: Decimal::ONE,
            price: d("98"),
            fee_rate: d("0.00055"),
            effective_at_ms: at + 5,
            available_at_ms: at + 6,
        })
        .unwrap();
    let closed = protection
        .apply(ProtectionEvent::Reconcile(Reconciliation {
            signal_ms: e.effective_at_ms,
            action_id: exit.action_id.unwrap(),
            kind: ReconciliationKind::Reduced,
            effective_at_ms: at + 5,
            available_at_ms: at + 6,
            remaining: ledger.view().open_quantity,
        }))
        .unwrap();
    assert_eq!(closed.phase, ProtectionPhase::Flat);
    assert_eq!(ledger.view().wallet_balance, d("993.6387625"));
    assert_eq!(ledger.view().open_quantity, Decimal::ZERO);
    assert_eq!(ledger.view().collateral, Decimal::ZERO);
    let pin = ledger.pin();
    drop(ledger);
    assert_eq!(
        open_ledger(&path, Some(&pin))
            .unwrap()
            .view()
            .wallet_balance,
        d("993.6387625")
    );
}

#[test]
fn conflicting_bar_cancels_pending_but_does_not_invent_liquidation() {
    use futures_lab::{
        ExitReason, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
        ProtectionPhase, create_protection,
    };
    let mut trend = warm();
    let e = trend.observe(input(&bar(20, "105", "100", "104"))).unwrap();
    let mut state = create_protection(
        "ETHUSDT",
        DatasetAvailability::SyntheticFixture,
        d("0.25"),
        500,
    )
    .unwrap();
    let at = e.decision_at_ms;
    let quote = PriceEvidence {
        symbol: "ETHUSDT",
        price: d("104"),
        effective_at_ms: at,
        available_at_ms: at,
        receipt: "fixture",
    };
    let p = ProtectionObservation {
        now_ms: at,
        bar: Some(&e),
        best_ask: Some(quote),
        best_bid: None,
        mark: Some(quote),
        possible_liquidation: false,
        emergency_reduction: false,
    };
    assert_eq!(
        state.apply(ProtectionEvent::Observe(p)).unwrap().phase,
        ProtectionPhase::Pending
    );
    let mut altered = bar(20, "106", "100", "105");
    altered.available_at_ms += 1;
    let conflict = trend.observe(input(&altered)).unwrap();
    assert_eq!(conflict.disposition, TrendDisposition::Conflict);
    let q = ProtectionObservation {
        now_ms: at + 1,
        bar: Some(&conflict),
        best_ask: None,
        ..p
    };
    let r = state.apply(ProtectionEvent::Observe(q)).unwrap();
    assert_eq!(r.phase, ProtectionPhase::Cancelling);
    assert_eq!(
        r.action,
        Some(ProtectionAction::CancelEntry(ExitReason::Emergency))
    );
    assert_eq!(r.reasons, vec![ExitReason::Emergency]);
    assert!(r.version_blocked);
}
