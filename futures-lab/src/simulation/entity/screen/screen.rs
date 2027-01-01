use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind},
        dataset::DatasetAvailability,
        decimal_grid::{multiply, units},
        ledger::PositionSide,
        lot_cost::{add, sub},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenOpenPosition {
    pub side: PositionSide,
    pub quantity: Decimal,
    pub entry_price: Decimal,
    pub signal_effective_ms: u64,
    pub signal_available_ms: u64,
    pub entry_decision_ms: u64,
    pub first_fill_effective_ms: u64,
    pub first_fill_available_ms: u64,
    pub stop: Decimal,
    pub profit: Option<Decimal>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenCosts {
    pub source_ref: String,
    pub available_at_ms: u64,
    pub tick_size: Decimal,
    pub adverse_fraction: Decimal,
    pub open_fee_rate: Decimal,
    pub close_fee_rate: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScreenLiquidation {
    Unknown,
    NoPositiveLong {
        source_ref: String,
        available_at_ms: u64,
    },
    Threshold {
        mark_price: Decimal,
        source_ref: String,
        available_at_ms: u64,
    },
}

#[derive(Clone, Copy)]
pub struct ScreenBarRequest<'a> {
    pub symbol: &'a str,
    pub availability: DatasetAvailability,
    pub kind: CandleKind,
    pub interval: CandleInterval,
    pub expected_start_ms: u64,
    pub as_of_ms: u64,
    pub bar: Option<&'a Candle>,
    pub position: &'a ScreenOpenPosition,
    pub costs: Option<&'a ScreenCosts>,
    pub liquidation: &'a ScreenLiquidation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenStatus {
    ScenarioOnly,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenUnknown {
    MissingBar,
    BarUnavailable,
    Gap,
    WrongPriceBasis,
    PositionNotKnownAtOpen,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTriggerReason {
    Liquidation,
    Stop,
    Profit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenPathOrder {
    HighThenLow,
    LowThenHigh,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenBarEvidence {
    pub start_ms: u64,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub receipt: String,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenTrigger {
    pub reason: ScreenTriggerReason,
    pub level: Decimal,
    pub mark_price: Decimal,
    pub opening_gap: bool,
    pub leg: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenUnpriced {
    NoTrigger,
    LiquidationUnpriced,
    MissingCosts,
    ProxyPriceInvalid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenCash {
    pub proxy_exit_price: Decimal,
    pub gross_pnl: Decimal,
    pub opening_fee: Decimal,
    pub closing_fee: Decimal,
    pub pnl_after_fees_before_funding: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenPath {
    pub order: ScreenPathOrder,
    pub trigger: Option<ScreenTrigger>,
    pub cash: Option<ScreenCash>,
    pub unpriced: Option<ScreenUnpriced>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenRange {
    pub worst: Decimal,
    pub best: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenBarReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub availability: DatasetAvailability,
    pub interval: CandleInterval,
    pub expected_start_ms: u64,
    pub expected_end_ms: u64,
    pub as_of_ms: u64,
    pub status: ScreenStatus,
    pub unknown: Option<ScreenUnknown>,
    pub position: Option<ScreenOpenPosition>,
    pub bar: Option<ScreenBarEvidence>,
    pub costs: Option<ScreenCosts>,
    pub liquidation: Option<ScreenLiquidation>,
    pub liquidation_touched: Option<bool>,
    pub ambiguous: bool,
    pub paths: Vec<ScreenPath>,
    pub conditional_fee_only_range: Option<ScreenRange>,
    pub path_assumption: &'static str,
    pub liquidation_assumption: &'static str,
    pub execution_proxy: &'static str,
    pub execution_verified: bool,
    pub funding_included: bool,
}

pub(super) fn receipt(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512
}

fn valid_position(p: &ScreenOpenPosition) -> bool {
    p.quantity > Decimal::ZERO
        && p.entry_price > Decimal::ZERO
        && p.stop > Decimal::ZERO
        && p.signal_effective_ms > 0
        && p.signal_effective_ms.is_multiple_of(3_600_000)
        && p.signal_effective_ms <= p.signal_available_ms
        && p.signal_available_ms <= p.entry_decision_ms
        && p.entry_decision_ms < p.first_fill_effective_ms
        && p.first_fill_effective_ms <= p.first_fill_available_ms
        && p.signal_effective_ms
            .checked_add(2000)
            .is_some_and(|deadline| p.first_fill_effective_ms < deadline)
        && match p.side {
            PositionSide::Long => {
                p.stop < p.entry_price && p.profit.is_none_or(|profit| profit > p.entry_price)
            }
            PositionSide::Short => {
                p.stop > p.entry_price
                    && p.profit
                        .is_none_or(|profit| profit > Decimal::ZERO && profit < p.entry_price)
            }
        }
}

pub(super) fn costs_at(
    costs: Option<&ScreenCosts>,
    decision_ms: u64,
) -> Result<Option<ScreenCosts>, Error> {
    let Some(c) = costs else {
        return Ok(None);
    };
    if c.available_at_ms > decision_ms {
        return Ok(None);
    }
    if c.available_at_ms == 0
        || !receipt(&c.source_ref)
        || c.tick_size <= Decimal::ZERO
        || c.adverse_fraction < Decimal::ZERO
        || c.adverse_fraction >= Decimal::ONE
        || c.open_fee_rate < Decimal::ZERO
        || c.open_fee_rate >= Decimal::ONE
        || c.close_fee_rate < Decimal::ZERO
        || c.close_fee_rate >= Decimal::ONE
    {
        return Err(Error::InvalidScreen);
    }
    Ok(Some(c.clone()))
}

fn known_liquidation(input: ScreenBarRequest<'_>) -> Result<ScreenLiquidation, Error> {
    let (source, available) = match input.liquidation {
        ScreenLiquidation::Unknown => return Ok(ScreenLiquidation::Unknown),
        ScreenLiquidation::NoPositiveLong {
            source_ref,
            available_at_ms,
        }
        | ScreenLiquidation::Threshold {
            source_ref,
            available_at_ms,
            ..
        } => (source_ref, *available_at_ms),
    };
    if available > input.expected_start_ms {
        return Ok(ScreenLiquidation::Unknown);
    }
    if available == 0
        || !receipt(source)
        || match input.liquidation {
            ScreenLiquidation::NoPositiveLong { .. } => input.position.side != PositionSide::Long,
            ScreenLiquidation::Threshold { mark_price, .. } => *mark_price <= Decimal::ZERO,
            ScreenLiquidation::Unknown => false,
        }
    {
        return Err(Error::InvalidScreen);
    }
    Ok(input.liquidation.clone())
}

fn breached(
    side: PositionSide,
    reason: ScreenTriggerReason,
    price: Decimal,
    level: Decimal,
) -> bool {
    match (side, reason) {
        (PositionSide::Long, ScreenTriggerReason::Profit) => price >= level,
        (PositionSide::Short, ScreenTriggerReason::Profit) => price <= level,
        (PositionSide::Long, _) => price <= level,
        (PositionSide::Short, _) => price >= level,
    }
}

fn levels(p: &ScreenOpenPosition, l: &ScreenLiquidation) -> Vec<(ScreenTriggerReason, Decimal)> {
    let mut result = Vec::with_capacity(3);
    if let ScreenLiquidation::Threshold { mark_price, .. } = l {
        result.push((ScreenTriggerReason::Liquidation, *mark_price));
    }
    result.push((ScreenTriggerReason::Stop, p.stop));
    if let Some(profit) = p.profit {
        result.push((ScreenTriggerReason::Profit, profit));
    }
    result
}

fn path_trigger(
    p: &ScreenOpenPosition,
    levels: &[(ScreenTriggerReason, Decimal)],
    points: [Decimal; 4],
) -> Option<ScreenTrigger> {
    if let Some(&(reason, level)) = levels
        .iter()
        .filter(|(reason, level)| breached(p.side, *reason, points[0], *level))
        .min_by_key(|(reason, _)| *reason)
    {
        return Some(ScreenTrigger {
            reason,
            level,
            mark_price: points[0],
            opening_gap: points[0] != level,
            leg: 0,
        });
    }
    for (index, leg) in points.windows(2).enumerate() {
        let from = leg[0];
        let to = leg[1];
        if let Some(&(reason, level)) = levels
            .iter()
            .filter(|(reason, level)| {
                !breached(p.side, *reason, from, *level) && breached(p.side, *reason, to, *level)
            })
            .min_by(|(left_reason, left), (right_reason, right)| {
                let order = if to > from {
                    left.cmp(right)
                } else {
                    right.cmp(left)
                };
                order.then_with(|| left_reason.cmp(right_reason))
            })
        {
            return Some(ScreenTrigger {
                reason,
                level,
                mark_price: level,
                opening_gap: false,
                leg: index as u8 + 1,
            });
        }
    }
    None
}

pub(super) fn adverse_price(
    price: Decimal,
    adverse_fraction: Decimal,
    tick_size: Decimal,
    buy: bool,
) -> Result<Decimal, Error> {
    let factor = if buy {
        add(Decimal::ONE, adverse_fraction)?
    } else {
        sub(Decimal::ONE, adverse_fraction)?
    };
    multiply(units(multiply(price, factor)?, tick_size, buy)?, tick_size)
}

fn evaluate_path(
    p: &ScreenOpenPosition,
    costs: Option<&ScreenCosts>,
    levels: &[(ScreenTriggerReason, Decimal)],
    order: ScreenPathOrder,
    points: [Decimal; 4],
) -> Result<ScreenPath, Error> {
    let trigger = path_trigger(p, levels, points);
    let mut result = ScreenPath {
        order,
        trigger,
        cash: None,
        unpriced: None,
    };
    let Some(t) = &result.trigger else {
        result.unpriced = Some(ScreenUnpriced::NoTrigger);
        return Ok(result);
    };
    if t.reason == ScreenTriggerReason::Liquidation {
        result.unpriced = Some(ScreenUnpriced::LiquidationUnpriced);
        return Ok(result);
    }
    let Some(c) = costs else {
        result.unpriced = Some(ScreenUnpriced::MissingCosts);
        return Ok(result);
    };
    let buy = p.side == PositionSide::Short;
    let proxy = adverse_price(t.mark_price, c.adverse_fraction, c.tick_size, buy)?;
    if proxy <= Decimal::ZERO {
        result.unpriced = Some(ScreenUnpriced::ProxyPriceInvalid);
        return Ok(result);
    }
    let entry = multiply(p.quantity, p.entry_price)?;
    let exit = multiply(p.quantity, proxy)?;
    let gross = if buy {
        sub(entry, exit)?
    } else {
        sub(exit, entry)?
    };
    let opening_fee = multiply(entry, c.open_fee_rate)?;
    let closing_fee = multiply(exit, c.close_fee_rate)?;
    result.cash = Some(ScreenCash {
        proxy_exit_price: proxy,
        gross_pnl: gross,
        opening_fee,
        closing_fee,
        pnl_after_fees_before_funding: sub(sub(gross, opening_fee)?, closing_fee)?,
    });
    Ok(result)
}

pub(crate) fn evaluate(input: ScreenBarRequest<'_>) -> Result<ScreenBarReport, Error> {
    if !matches!(input.symbol, "BTCUSDT" | "ETHUSDT")
        || input.expected_start_ms == 0
        || !input
            .expected_start_ms
            .is_multiple_of(input.interval.milliseconds())
        || !valid_position(input.position)
    {
        return Err(Error::InvalidScreen);
    }
    let expected_end = input
        .expected_start_ms
        .checked_add(input.interval.milliseconds())
        .ok_or(Error::InvalidScreen)?;
    let mut r = ScreenBarReport {
        model_version: "F1-screen-bar-path-v1",
        symbol: input.symbol.to_owned(),
        availability: input.availability,
        interval: input.interval,
        expected_start_ms: input.expected_start_ms,
        expected_end_ms: expected_end,
        as_of_ms: input.as_of_ms,
        status: ScreenStatus::Unknown,
        unknown: None,
        position: None,
        bar: None,
        costs: None,
        liquidation: None,
        liquidation_touched: None,
        ambiguous: false,
        paths: vec![],
        conditional_fee_only_range: None,
        path_assumption: "continuous_monotone_open_extremes_close_two_paths",
        liquidation_assumption: "frozen_prebar_boundary_not_liquidation_execution",
        execution_proxy: "conditional_mark_price_proxy_no_book_or_latency",
        execution_verified: false,
        funding_included: false,
    };
    if input.kind != CandleKind::Mark {
        r.unknown = Some(ScreenUnknown::WrongPriceBasis);
        return Ok(r);
    }
    if input.as_of_ms < expected_end {
        r.unknown = Some(ScreenUnknown::BarUnavailable);
        return Ok(r);
    }
    let Some(b) = input.bar else {
        r.unknown = Some(ScreenUnknown::MissingBar);
        return Ok(r);
    };
    if b.available_at_ms > input.as_of_ms {
        r.unknown = Some(ScreenUnknown::BarUnavailable);
        return Ok(r);
    }
    if b.start_ms != input.expected_start_ms {
        r.unknown = Some(ScreenUnknown::Gap);
        return Ok(r);
    }
    if b.effective_at_ms != expected_end
        || b.available_at_ms < b.effective_at_ms
        || !b.values.valid(CandleKind::Mark)
        || !receipt(&b.receipt)
    {
        return Err(Error::InvalidScreen);
    }
    if input.position.first_fill_available_ms > input.expected_start_ms {
        r.unknown = Some(ScreenUnknown::PositionNotKnownAtOpen);
        return Ok(r);
    }
    let costs = costs_at(input.costs, input.position.entry_decision_ms)?;
    let liquidation = known_liquidation(input)?;
    let levels = levels(input.position, &liquidation);
    let v = &b.values;
    let liq_touched = match liquidation {
        ScreenLiquidation::Unknown => None,
        ScreenLiquidation::NoPositiveLong { .. } => Some(false),
        ScreenLiquidation::Threshold { mark_price, .. } => Some(breached(
            input.position.side,
            ScreenTriggerReason::Liquidation,
            if input.position.side == PositionSide::Long {
                v.low
            } else {
                v.high
            },
            mark_price,
        )),
    };
    let high = evaluate_path(
        input.position,
        costs.as_ref(),
        &levels,
        ScreenPathOrder::HighThenLow,
        [v.open, v.high, v.low, v.close],
    )?;
    let low = evaluate_path(
        input.position,
        costs.as_ref(),
        &levels,
        ScreenPathOrder::LowThenHigh,
        [v.open, v.low, v.high, v.close],
    )?;
    r.ambiguous = high.trigger.as_ref().map(|t| (t.reason, t.mark_price))
        != low.trigger.as_ref().map(|t| (t.reason, t.mark_price));
    if liq_touched == Some(false)
        && let (Some(a), Some(b)) = (&high.cash, &low.cash)
    {
        r.conditional_fee_only_range = Some(ScreenRange {
            worst: a
                .pnl_after_fees_before_funding
                .min(b.pnl_after_fees_before_funding),
            best: a
                .pnl_after_fees_before_funding
                .max(b.pnl_after_fees_before_funding),
        });
    }
    r.status = ScreenStatus::ScenarioOnly;
    r.position = Some(input.position.clone());
    r.bar = Some(ScreenBarEvidence {
        start_ms: b.start_ms,
        effective_at_ms: b.effective_at_ms,
        available_at_ms: b.available_at_ms,
        receipt: b.receipt.clone(),
        open: v.open,
        high: v.high,
        low: v.low,
        close: v.close,
    });
    r.costs = costs;
    r.liquidation = Some(liquidation);
    r.liquidation_touched = liq_touched;
    r.paths = vec![high, low];
    Ok(r)
}
