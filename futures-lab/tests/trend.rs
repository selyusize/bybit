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
