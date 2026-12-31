use super::{
    book::{DepthInput, add, depth, sub, valid_levels},
    funding::{FundingInput, FundingPlan, assess},
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        funding_history::{FundingEstimate, FundingHistory, SettledFunding},
        ledger::PositionSide,
        market_snapshot::{InstrumentSpec, Stamp},
        protection::PriceEvidence,
        trading_terms::{EvidenceKind, FeeRates, TermVersion, TradingTerms},
    },
};
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct BookLevel {
    pub price: Decimal,
    pub quantity: Decimal,
}

#[derive(Clone, Copy, Debug)]
pub struct BookEvidence<'a> {
    pub symbol: &'a str,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub receipt: &'a str,
    pub bids: &'a [BookLevel],
    pub asks: &'a [BookLevel],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CostProfile {
    Baseline,
    Stress,
}

#[derive(Clone, Copy)]
pub enum FundingBasis<'a> {
    Historical(&'a FundingHistory),
    SpecificationBound,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FundingBasisKind {
    HistoricalP99,
    SpecificationBoundScenario,
}

#[derive(Clone, Copy)]
pub struct LotCostRequest<'a> {
    pub spec: &'a InstrumentSpec,
    pub spec_stamp: &'a Stamp,
    pub terms: &'a TradingTerms,
    pub side: PositionSide,
    pub quantity: Decimal,
    pub reference_price: Decimal,
    pub stop_price: Decimal,
    pub mark: PriceEvidence<'a>,
    pub book: BookEvidence<'a>,
    pub estimate: &'a FundingEstimate,
    pub funding_basis: FundingBasis<'a>,
    pub profile: CostProfile,
    pub as_of_ms: u64,
    pub max_quote_age_ms: u64,
    pub max_spec_age_ms: u64,
    pub max_funding_age_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CostReason {
    EntryDepth,
    ExitDepth,
    BelowEntryMinimum,
    BelowExitMinimum,
    AboveMarketMaximum,
    ZeroLoss,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct LotCostReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub profile: CostProfile,
    pub side: PositionSide,
    pub decision_ms: u64,
    pub quantity: Decimal,
    pub tick_size: Decimal,
    pub qty_step: Decimal,
    pub reference_price: Decimal,
    pub stop_price: Decimal,
    pub mark_price: Decimal,
    pub entry_bad: Option<Decimal>,
    pub exit_bad: Option<Decimal>,
    pub entry_depth: Decimal,
    pub exit_depth: Decimal,
    pub entry_notional: Option<Decimal>,
    pub exit_notional: Option<Decimal>,
    pub entry_minimum_price: Option<Decimal>,
    pub exit_minimum_price: Option<Decimal>,
    pub price_loss: Option<Decimal>,
    pub fee_open: Option<Decimal>,
    pub fee_close: Option<Decimal>,
    pub funding_reserve: Option<Decimal>,
    pub total_loss: Option<Decimal>,
    pub reasons: Vec<CostReason>,
    pub adverse_fraction: Decimal,
    pub funding_basis: FundingBasisKind,
    pub funding_rate_abs: Decimal,
    pub funding_estimated_rate: Decimal,
    pub funding_settlements: usize,
    pub funding_history_count: usize,
    pub funding_history_sha256: Option<String>,
    pub funding_history_range: Option<(u64, u64)>,
    pub funding_assumed_schedule: bool,
    pub funding_interval_revisions: Vec<u64>,
    pub funding_stress_notional: Option<Decimal>,
    pub fee_revision: u64,
    pub fee_evidence: EvidenceKind,
    pub fee_source_ref: String,
    pub taker_fee: Decimal,
    pub exit_taker_fee: Decimal,
    pub exit_fee_revision: u64,
    pub exit_fee_source_ref: String,
    pub fee_assumed_schedule: bool,
    pub book_effective_at_ms: u64,
    pub book_available_at_ms: u64,
    pub book_receipt: String,
    pub mark_effective_at_ms: u64,
    pub mark_available_at_ms: u64,
    pub mark_receipt: String,
    pub spec_effective_at_ms: u64,
    pub spec_available_at_ms: u64,
    pub spec_receipt: String,
    pub spec_sha256: String,
    pub funding_receipt: String,
    pub funding_available_at_ms: u64,
}

fn observed(effective: u64, available: u64, now: u64, age: u64, receipt: &str) -> bool {
    age > 0
        && effective > 0
        && effective <= available
        && available <= now
        && now - effective <= age
        && !receipt.trim().is_empty()
        && receipt.len() <= 512
}

pub(crate) fn evaluate(
    input: LotCostRequest<'_>,
    history_range: Option<(u64, u64)>,
    history_records: &BTreeMap<u64, &SettledFunding>,
) -> Result<LotCostReport, Error> {
    prepare(input, history_range, history_records)?.evaluate(input.quantity)
}

pub(crate) struct PreparedCost<'a> {
    input: LotCostRequest<'a>,
    fee: &'a TermVersion<FeeRates>,
    exit_fee: &'a TermVersion<FeeRates>,
    fee_assumed_schedule: bool,
    plan: FundingPlan,
    history_range: Option<(u64, u64)>,
}

pub(crate) fn prepare<'a>(
    input: LotCostRequest<'a>,
    history_range: Option<(u64, u64)>,
    history_records: &BTreeMap<u64, &SettledFunding>,
) -> Result<PreparedCost<'a>, Error> {
    let s = input.spec;
    let at = input.as_of_ms;
    if !matches!(s.symbol.as_str(), "BTCUSDT" | "ETHUSDT")
        || s.symbol != input.terms.symbol()
        || s.symbol != input.book.symbol
        || s.symbol != input.mark.symbol
        || s.symbol != input.estimate.symbol
        || s.contract_type != "LinearPerpetual"
        || s.status != "Trading"
        || s.quote_coin != "USDT"
        || s.settle_coin != "USDT"
        || s.launch_time_ms == 0
        || s.launch_time_ms > at
        || (s.delivery_time_ms != 0 && s.delivery_time_ms <= at)
        || s.min_price <= Decimal::ZERO
        || s.max_price < s.min_price
        || s.tick_size <= Decimal::ZERO
        || s.qty_step <= Decimal::ZERO
        || s.min_qty <= Decimal::ZERO
        || s.max_market_qty < s.min_qty
        || s.min_notional <= Decimal::ZERO
        || s.min_qty.checked_rem(s.qty_step) != Some(Decimal::ZERO)
        || s.max_market_qty.checked_rem(s.qty_step) != Some(Decimal::ZERO)
        || input.reference_price < s.min_price
        || input.reference_price > s.max_price
        || input.stop_price < s.min_price
        || input.stop_price > s.max_price
        || input.reference_price.checked_rem(s.tick_size) != Some(Decimal::ZERO)
        || input.stop_price.checked_rem(s.tick_size) != Some(Decimal::ZERO)
        || input.mark.price <= Decimal::ZERO
        || match input.side {
            PositionSide::Long => {
                input.stop_price >= input.reference_price || input.stop_price >= input.mark.price
            }
            PositionSide::Short => {
                input.stop_price <= input.reference_price || input.stop_price <= input.mark.price
            }
        }
        || s.upper_funding_rate < Decimal::ZERO
        || s.upper_funding_rate >= Decimal::ONE
        || s.lower_funding_rate > Decimal::ZERO
        || s.lower_funding_rate <= -Decimal::ONE
        || input.estimate.estimated_rate < s.lower_funding_rate
        || input.estimate.estimated_rate > s.upper_funding_rate
        || !observed(
            input.spec_stamp.effective_at_ms,
            input.spec_stamp.available_at_ms,
            at,
            input.max_spec_age_ms,
            &input.spec_stamp.receipt,
        )
        || input.spec_stamp.raw_sha256.len() != 64
        || !input
            .spec_stamp
            .raw_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
        || !observed(
            input.book.effective_at_ms,
            input.book.available_at_ms,
            at,
            input.max_quote_age_ms,
            input.book.receipt,
        )
        || !observed(
            input.mark.effective_at_ms,
            input.mark.available_at_ms,
            at,
            input.max_quote_age_ms,
            input.mark.receipt,
        )
        || !observed(
            input.estimate.available_at_ms,
            input.estimate.available_at_ms,
            at,
            input.max_funding_age_ms,
            &input.estimate.receipt,
        )
        || !valid_levels(input.book.asks, s, true)
        || !valid_levels(input.book.bids, s, false)
        || input.book.bids[0].price >= input.book.asks[0].price
    {
        return Err(Error::InvalidLotCost);
    }
    let fee = input.terms.fee_at(at, at).ok_or(Error::LotCostTerms)?;
    let interval = input.terms.interval_at(at, at).ok_or(Error::LotCostTerms)?;
    let horizon = at
        .checked_add(7 * 86_400_000 + 1)
        .ok_or(Error::Arithmetic)?;
    let mut exit_fee = fee;
    let mut fee_assumed_schedule = false;
    for window in input.terms.boundaries(at, horizon, at).windows(2) {
        if let Some(version) = input.terms.fee_at(window[0], at) {
            if version.value.taker_rate > exit_fee.value.taker_rate {
                exit_fee = version;
            }
        } else {
            fee_assumed_schedule = true;
        }
    }
    if u32::from(interval.value.minutes) != s.funding_interval_minutes
        || input.estimate.settlement_ms != interval.value.first_at_or_after(at)?
    {
        return Err(Error::LotCostTerms);
    }
    let historical = matches!(input.funding_basis, FundingBasis::Historical(_));
    let plan = assess(FundingInput {
        terms: input.terms,
        now: at,
        current_abs: input.estimate.estimated_rate.abs(),
        specification_bound: s.upper_funding_rate.max(s.lower_funding_rate.abs()),
        historical,
        history_range,
        records: history_records,
    })?;
    Ok(PreparedCost {
        input,
        fee,
        exit_fee,
        fee_assumed_schedule,
        plan,
        history_range,
    })
}

impl PreparedCost<'_> {
    pub(crate) fn evaluate(&self, quantity: Decimal) -> Result<LotCostReport, Error> {
        let input = self.input;
        let s = input.spec;
        let at = input.as_of_ms;
        if quantity <= Decimal::ZERO || quantity.checked_rem(s.qty_step) != Some(Decimal::ZERO) {
            return Err(Error::InvalidLotCost);
        }
        let fee = self.fee;
        let exit_fee = self.exit_fee;
        let fee_assumed_schedule = self.fee_assumed_schedule;
        let plan = &self.plan;
        let history_range = self.history_range;
        let historical = matches!(input.funding_basis, FundingBasis::Historical(_));
        let extra = match input.profile {
            CostProfile::Baseline => Decimal::new(5, 4),
            CostProfile::Stress => Decimal::new(15, 4),
        };
        let buy = input.side == PositionSide::Long;
        let (entry_levels, exit_levels) = if buy {
            (input.book.asks, input.book.bids)
        } else {
            (input.book.bids, input.book.asks)
        };
        let shift = sub(input.stop_price, input.mark.price)?;
        let exit_anchor = add(exit_levels[0].price, shift)?;
        let entry = depth(DepthInput {
            levels: entry_levels,
            buy,
            quantity,
            anchor: input.reference_price,
            shift: Decimal::ZERO,
            extra,
            limit: Decimal::new(20, 4),
            spec: s,
        })?;
        let exit = depth(DepthInput {
            levels: exit_levels,
            buy: !buy,
            quantity,
            anchor: exit_anchor,
            shift,
            extra,
            limit: Decimal::new(50, 4),
            spec: s,
        })?;
        let mut reasons = Vec::new();
        if entry.price.is_none() {
            reasons.push(CostReason::EntryDepth);
        }
        if exit.price.is_none() {
            reasons.push(CostReason::ExitDepth);
        }
        if quantity < s.min_qty
            || entry
                .minimum_price
                .map(|p| multiply(quantity, p.min(input.reference_price)))
                .transpose()?
                .is_some_and(|n| n < s.min_notional)
        {
            reasons.push(CostReason::BelowEntryMinimum);
        }
        if quantity < s.min_qty
            || exit
                .minimum_price
                .map(|p| multiply(quantity, p))
                .transpose()?
                .is_some_and(|n| n < s.min_notional)
        {
            reasons.push(CostReason::BelowExitMinimum);
        }
        if quantity > s.max_market_qty {
            reasons.push(CostReason::AboveMarketMaximum);
        }
        let entry_notional = entry.price.map(|p| multiply(quantity, p)).transpose()?;
        let exit_notional = exit.price.map(|p| multiply(quantity, p)).transpose()?;
        let fee_open = entry_notional
            .map(|n| multiply(n, fee.value.taker_rate))
            .transpose()?;
        let fee_close = exit_notional
            .map(|n| multiply(n, exit_fee.value.taker_rate))
            .transpose()?;
        let (price_loss, funding_stress_notional, funding_reserve, total_loss) =
            match (entry_notional, exit_notional, fee_open, fee_close) {
                (Some(en), Some(ex), Some(fo), Some(fc)) => {
                    let loss = if buy { sub(en, ex)? } else { sub(ex, en)? }.max(Decimal::ZERO);
                    let stress_notional = en.max(ex).max(multiply(
                        quantity,
                        input
                            .mark
                            .price
                            .max(input.reference_price)
                            .max(input.stop_price),
                    )?);
                    let reserve = multiply(
                        multiply(stress_notional, plan.rate)?,
                        Decimal::from(plan.settlements as u64),
                    )?;
                    let total = add(add(add(loss, fo)?, fc)?, reserve)?;
                    if total.is_zero() {
                        reasons.push(CostReason::ZeroLoss);
                    }
                    (
                        Some(loss),
                        Some(stress_notional),
                        Some(reserve),
                        Some(total),
                    )
                }
                _ => (None, None, None, None),
            };
        Ok(LotCostReport {
            model_version: "F1-001-lot-cost-v1",
            symbol: s.symbol.clone(),
            profile: input.profile,
            side: input.side,
            decision_ms: at,
            quantity,
            tick_size: s.tick_size,
            qty_step: s.qty_step,
            reference_price: input.reference_price,
            stop_price: input.stop_price,
            mark_price: input.mark.price,
            entry_bad: entry.price,
            exit_bad: exit.price,
            entry_depth: entry.available,
            exit_depth: exit.available,
            entry_notional,
            exit_notional,
            entry_minimum_price: entry.minimum_price,
            exit_minimum_price: exit.minimum_price,
            price_loss,
            fee_open,
            fee_close,
            funding_reserve,
            total_loss,
            reasons,
            adverse_fraction: extra,
            funding_basis: if historical {
                FundingBasisKind::HistoricalP99
            } else {
                FundingBasisKind::SpecificationBoundScenario
            },
            funding_rate_abs: plan.rate,
            funding_estimated_rate: input.estimate.estimated_rate,
            funding_settlements: plan.settlements,
            funding_history_count: plan.history_count,
            funding_history_sha256: plan.history_sha256.clone(),
            funding_history_range: history_range,
            funding_assumed_schedule: plan.assumed_schedule,
            funding_interval_revisions: plan.interval_revisions.clone(),
            funding_stress_notional,
            fee_revision: fee.revision,
            fee_evidence: fee.evidence,
            fee_source_ref: fee.source_ref.clone(),
            taker_fee: fee.value.taker_rate,
            exit_taker_fee: exit_fee.value.taker_rate,
            exit_fee_revision: exit_fee.revision,
            exit_fee_source_ref: exit_fee.source_ref.clone(),
            fee_assumed_schedule,
            book_effective_at_ms: input.book.effective_at_ms,
            book_available_at_ms: input.book.available_at_ms,
            book_receipt: input.book.receipt.to_owned(),
            mark_effective_at_ms: input.mark.effective_at_ms,
            mark_available_at_ms: input.mark.available_at_ms,
            mark_receipt: input.mark.receipt.to_owned(),
            spec_effective_at_ms: input.spec_stamp.effective_at_ms,
            spec_available_at_ms: input.spec_stamp.available_at_ms,
            spec_receipt: input.spec_stamp.receipt.clone(),
            spec_sha256: input.spec_stamp.raw_sha256.clone(),
            funding_receipt: input.estimate.receipt.clone(),
            funding_available_at_ms: input.estimate.available_at_ms,
        })
    }
}
