use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind, CandleValues},
        dataset::DatasetAvailability,
        ledger::PositionSide,
    },
};
use rust_decimal::Decimal;
use serde::Serialize;
use std::{cmp::Ordering, collections::VecDeque};

const HOUR_MS: u64 = 3_600_000;
const CHANNEL: usize = 20;
const EXIT_CHANNEL: usize = 10;
const DIRECTION_HOURS: usize = 24;
const VOLATILITY_HOURS: usize = 720;
const RETAIN: usize = VOLATILITY_HOURS + CHANNEL + 1;
const ENTRY_MS: u64 = 2_000;
const VERSION: &str = "F1-001-trend-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendExposure {
    Flat,
    Position,
    Pending,
    Unknown,
}

pub struct TrendInput<'a> {
    pub symbol: &'a str,
    pub kind: CandleKind,
    pub interval: CandleInterval,
    pub finalized: bool,
    pub candle: &'a Candle,
    pub decision_at_ms: u64,
    pub exposure: TrendExposure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendDisposition {
    Unconfirmed,
    Warmup,
    Gap,
    Duplicate,
    Late,
    Conflict,
    ConflictBlocked,
    ZeroVolatility,
    Equality,
    InsideChannel,
    ExposureBlocked,
    Expired,
    Candidate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendDirection {
    Rising,
    Falling,
    Flat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendVolatility {
    High,
    Normal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrendRegime {
    Unknown,
    Known {
        direction: TrendDirection,
        volatility: TrendVolatility,
        ratio: Decimal,
        previous_p75: Decimal,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TrendReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub availability_model: DatasetAvailability,
    pub start_ms: u64,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub decision_at_ms: u64,
    pub entry_deadline_ms: u64,
    pub receipt: String,
    pub exposure: TrendExposure,
    pub disposition: TrendDisposition,
    pub consecutive_bars: u64,
    pub missing_hours: u64,
    pub true_range: Option<Decimal>,
    pub average_true_range: Option<Decimal>,
    pub channel_high: Option<Decimal>,
    pub channel_low: Option<Decimal>,
    pub close_price: Decimal,
    pub exit_channel_high: Option<Decimal>,
    pub exit_channel_low: Option<Decimal>,
    pub breakout: Option<PositionSide>,
    pub candidate: Option<PositionSide>,
    pub regime: TrendRegime,
}

struct Bar {
    start_ms: u64,
    values: CandleValues,
    tr: Option<Decimal>,
    ratio: Option<Decimal>,
}

pub(crate) struct TrendState {
    symbol: String,
    availability: DatasetAvailability,
    bars: VecDeque<Bar>,
    consecutive: u64,
    last_decision: u64,
    last_available: u64,
    conflicted: bool,
}

fn sub(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let v = a.checked_sub(b).ok_or(Error::Arithmetic)?;
    if v.checked_add(b) != Some(a) || a.checked_sub(v) != Some(b) {
        return Err(Error::Arithmetic);
    }
    Ok(v)
}

fn add(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let v = a.checked_add(b).ok_or(Error::Arithmetic)?;
    if v.checked_sub(b) != Some(a) || v.checked_sub(a) != Some(b) {
        return Err(Error::Arithmetic);
    }
    Ok(v)
}

fn tr(values: &CandleValues, prev_close: Decimal) -> Result<Decimal, Error> {
    Ok(sub(values.high, values.low)?
        .max(sub(values.high, prev_close)?.abs())
        .max(sub(values.low, prev_close)?.abs()))
}

fn regime(bars: &VecDeque<Bar>, close: Decimal, ratio: Decimal) -> TrendRegime {
    let mut previous: Vec<Decimal> = bars
        .iter()
        .rev()
        .take(VOLATILITY_HOURS)
        .filter_map(|bar| bar.ratio)
        .collect();
    if previous.len() != VOLATILITY_HOURS || bars.len() < DIRECTION_HOURS {
        return TrendRegime::Unknown;
    }
    let Some(prior) = bars.iter().rev().nth(DIRECTION_HOURS - 1) else {
        return TrendRegime::Unknown;
    };
    previous.sort_unstable();
    let p75 = previous[VOLATILITY_HOURS * 3 / 4 - 1];
    let direction = match close.cmp(&prior.values.close) {
        Ordering::Greater => TrendDirection::Rising,
        Ordering::Less => TrendDirection::Falling,
        Ordering::Equal => TrendDirection::Flat,
    };
    TrendRegime::Known {
        direction,
        volatility: if ratio > p75 {
            TrendVolatility::High
        } else {
            TrendVolatility::Normal
        },
        ratio,
        previous_p75: p75,
    }
}

impl TrendState {
    pub(crate) fn new(symbol: &str, availability: DatasetAvailability) -> Result<Self, Error> {
        if !matches!(symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        Ok(Self {
            symbol: symbol.to_owned(),
            availability,
            bars: VecDeque::with_capacity(RETAIN),
            consecutive: 0,
            last_decision: 0,
            last_available: 0,
            conflicted: false,
        })
    }

    pub(crate) fn observe(&mut self, input: TrendInput<'_>) -> Result<TrendReport, Error> {
        let c = input.candle;
        let close_time = c.start_ms.checked_add(HOUR_MS).ok_or(Error::Arithmetic)?;
        let deadline = close_time.checked_add(ENTRY_MS).ok_or(Error::Arithmetic)?;
        if input.symbol != self.symbol
            || input.kind != CandleKind::Contract
            || input.interval != CandleInterval::Hour
            || c.start_ms == 0
            || !c.start_ms.is_multiple_of(HOUR_MS)
            || c.receipt.trim().is_empty()
            || c.receipt.len() > 512
            || !c.values.valid(CandleKind::Contract)
            || (input.finalized && c.effective_at_ms != close_time)
        {
            return Err(Error::InvalidTrendCandle);
        }
        if c.available_at_ms == 0
            || c.available_at_ms > input.decision_at_ms
            || input.decision_at_ms < self.last_decision
            || (input.finalized && c.available_at_ms < close_time)
        {
            return Err(Error::TrendClock);
        }
        let mut report = TrendReport {
            model_version: VERSION,
            symbol: self.symbol.clone(),
            availability_model: self.availability,
            start_ms: c.start_ms,
            effective_at_ms: c.effective_at_ms,
            available_at_ms: c.available_at_ms,
            decision_at_ms: input.decision_at_ms,
            entry_deadline_ms: deadline,
            receipt: c.receipt.clone(),
            exposure: input.exposure,
            disposition: TrendDisposition::Warmup,
            consecutive_bars: self.consecutive,
            missing_hours: 0,
            true_range: None,
            average_true_range: None,
            channel_high: None,
            channel_low: None,
            close_price: c.values.close,
            exit_channel_high: None,
            exit_channel_low: None,
            breakout: None,
            candidate: None,
            regime: TrendRegime::Unknown,
        };
        if self.conflicted {
            report.disposition = TrendDisposition::ConflictBlocked;
            self.last_decision = input.decision_at_ms;
            return Ok(report);
        }
        if !input.finalized {
            report.disposition = TrendDisposition::Unconfirmed;
            self.last_decision = input.decision_at_ms;
            return Ok(report);
        }
        if let Some(last) = self.bars.back()
            && c.start_ms <= last.start_ms
        {
            report.disposition = match self.bars.iter().find(|bar| bar.start_ms == c.start_ms) {
                Some(prior) if prior.values == c.values => TrendDisposition::Duplicate,
                Some(_) => {
                    self.conflicted = true;
                    TrendDisposition::Conflict
                }
                None => TrendDisposition::Late,
            };
            self.last_decision = input.decision_at_ms;
            return Ok(report);
        }
        if c.available_at_ms < self.last_available {
            return Err(Error::TrendClock);
        }
        let missing = self
            .bars
            .back()
            .map_or(0, |last| (c.start_ms - last.start_ms) / HOUR_MS - 1);
        let consecutive = if missing > 0 {
            1
        } else {
            self.consecutive.checked_add(1).ok_or(Error::Arithmetic)?
        };
        let mut ratio = None;
        if missing > 0 {
            report.missing_hours = missing;
            report.disposition = TrendDisposition::Gap;
        } else if let Some(last) = self.bars.back() {
            if consecutive > EXIT_CHANNEL as u64 {
                report.exit_channel_high = self
                    .bars
                    .iter()
                    .rev()
                    .take(EXIT_CHANNEL)
                    .map(|p| p.values.high)
                    .max();
                report.exit_channel_low = self
                    .bars
                    .iter()
                    .rev()
                    .take(EXIT_CHANNEL)
                    .map(|p| p.values.low)
                    .min();
            }
            let current_tr = tr(&c.values, last.values.close)?;
            report.true_range = Some(current_tr);
            if consecutive > CHANNEL as u64 {
                let mut total = current_tr;
                for prior in self.bars.iter().rev().take(CHANNEL - 1) {
                    total = add(total, prior.tr.ok_or(Error::InvalidTrendCandle)?)?;
                }
                let a = total
                    .checked_div(Decimal::from(CHANNEL as u32))
                    .ok_or(Error::Arithmetic)?;
                if a.checked_mul(Decimal::from(CHANNEL as u32)) != Some(total) {
                    return Err(Error::Arithmetic);
                }
                report.average_true_range = Some(a);
                let high = self
                    .bars
                    .iter()
                    .rev()
                    .take(CHANNEL)
                    .map(|p| p.values.high)
                    .max()
                    .ok_or(Error::InvalidTrendCandle)?;
                let low = self
                    .bars
                    .iter()
                    .rev()
                    .take(CHANNEL)
                    .map(|p| p.values.low)
                    .min()
                    .ok_or(Error::InvalidTrendCandle)?;
                report.channel_high = Some(high);
                report.channel_low = Some(low);
                let current_ratio = a.checked_div(c.values.close).ok_or(Error::Arithmetic)?;
                if current_ratio.is_zero() && !a.is_zero() {
                    return Err(Error::Arithmetic);
                }
                ratio = Some(current_ratio);
                report.regime = regime(&self.bars, c.values.close, current_ratio);
                report.breakout = if c.values.close > high {
                    Some(PositionSide::Long)
                } else if c.values.close < low {
                    Some(PositionSide::Short)
                } else {
                    None
                };
                report.disposition = if a.is_zero() {
                    TrendDisposition::ZeroVolatility
                } else if c.values.close == high || c.values.close == low {
                    TrendDisposition::Equality
                } else if report.breakout.is_none() {
                    TrendDisposition::InsideChannel
                } else if input.exposure != TrendExposure::Flat {
                    TrendDisposition::ExposureBlocked
                } else if input.decision_at_ms >= deadline {
                    TrendDisposition::Expired
                } else {
                    report.candidate = report.breakout;
                    TrendDisposition::Candidate
                };
            }
        }
        report.consecutive_bars = consecutive;
        if missing > 0 {
            self.bars.clear();
        }
        if self.bars.len() == RETAIN {
            self.bars.pop_front();
        }
        self.bars.push_back(Bar {
            start_ms: c.start_ms,
            values: c.values.clone(),
            tr: report.true_range,
            ratio,
        });
        self.consecutive = consecutive;
        self.last_decision = input.decision_at_ms;
        self.last_available = c.available_at_ms;
        Ok(report)
    }
}
