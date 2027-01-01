use super::{
    ScreenArchiveHeader, ScreenArchiveReport, ScreenCandidatePlan, ScreenCandidateReport,
    ScreenCosts, ScreenEntryPriceModel, ScreenEntryScenario,
    entry::entry_limit_price,
    screen::{adverse_price, costs_at, receipt},
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::{multiply, units},
        ledger::{LedgerMark, LedgerView, PositionSide},
        lot_cost::{add, sub},
        margin::{
            self, LiquidationBoundary, MarginMode, MarginReport, MarginRequest, MarginStatus,
        },
        market_snapshot::InstrumentSpec,
        protection::{HOLD_MS, stop_crossed, stop_level},
        trading_terms::{EvidenceKind, TermVersion, TradingTerms},
        trend::TrendExposure,
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CANDIDATES: u32 = 100_000;
const FUZZ_MS: u64 = 5_000;

#[derive(Clone, Copy)]
pub enum ScreenSizingCandidate<'a> {
    Actual {
        row: &'a ScreenCandidateReport,
        scenario: &'a ScreenEntryScenario,
    },
    Archive {
        header: &'a ScreenArchiveHeader,
        row: &'a ScreenArchiveReport,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingCapital {
    pub source_ref: String,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub day_start_ms: u64,
    pub day_start_available_ms: u64,
    pub conservative_equity: Decimal,
    pub day_start_equity: Decimal,
    pub free_balance: Decimal,
}

#[derive(Clone, Copy)]
pub struct ScreenSizingRequest<'a> {
    pub candidate: ScreenSizingCandidate<'a>,
    pub spec: Option<&'a TermVersion<InstrumentSpec>>,
    pub terms: &'a TradingTerms,
    pub capital: Option<&'a ScreenSizingCapital>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSizingDisposition {
    ConditionalQuantity,
    SkipSize,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSizingUnknown {
    SpecUnavailable,
    CapitalUnavailable,
    CostsUnavailable,
    FeeTerms,
    TierTerms,
    TierScheduleChanges,
    FundingTerms,
    FeeMismatch,
    UnsupportedPriceModel,
    UnsupportedMarginModel,
    TierCoverage,
    GridLimit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSizingReason {
    NoCandidate,
    EntryLimit,
    PriceRange,
    InvalidRiskGeometry,
    BelowMinimum,
    AboveMarketMaximum,
    LossBudget,
    Nominal,
    FreeReserve,
    LeverageUnsupported,
    TierCoverage,
    Margin,
    LiquidationBuffer,
    StressMark,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenTermProof {
    pub revision: u64,
    pub effective_from_ms: u64,
    pub effective_until_ms: u64,
    pub available_at_ms: u64,
    pub source_ref: String,
    pub evidence: EvidenceKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingSpecProof {
    pub term: ScreenTermProof,
    pub tick_size: Decimal,
    pub quantity_step: Decimal,
    pub minimum_quantity: Decimal,
    pub minimum_notional: Decimal,
    pub maximum_market_quantity: Decimal,
    pub minimum_price: Decimal,
    pub maximum_price: Decimal,
    pub minimum_leverage: Decimal,
    pub maximum_leverage: Decimal,
    pub leverage_step: Decimal,
    pub funding_interval_minutes: u32,
    pub upper_funding_rate: Decimal,
    pub lower_funding_rate: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingPrices {
    pub reference: Decimal,
    pub entry_proxy: Decimal,
    pub entry_limit: Decimal,
    pub exit_proxy: Decimal,
    pub stop: Decimal,
    pub mark_at_decision: Decimal,
    pub adverse_fraction: Decimal,
    pub funding_stress_mark_proxy: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingFunding {
    pub settlement_count: usize,
    pub settlement_times_ms: Vec<u64>,
    pub interval_terms: Vec<ScreenTermProof>,
    pub from_ms: u64,
    pub until_exclusive_ms: u64,
    pub absolute_rate_bound: Decimal,
    pub mark_proxy: Decimal,
    pub assumption: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingMarginProxy {
    pub model_version: &'static str,
    pub mark_proxy: Decimal,
    pub status: MarginStatus,
    pub boundary: LiquidationBoundary,
    pub entry_tier_id: u64,
    pub mark_tier_id: u64,
    pub maintenance_margin: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenSizingLot {
    pub quantity: Decimal,
    pub entry_notional: Decimal,
    pub exit_notional: Decimal,
    pub price_loss: Decimal,
    pub open_fee: Decimal,
    pub exit_fee: Decimal,
    pub funding_reserve: Decimal,
    pub total_loss: Decimal,
    pub initial_margin: Decimal,
    pub close_reserve: Decimal,
    pub free_after_reservations: Decimal,
    pub remaining_loss_budget: Decimal,
    pub current_margin: Option<ScreenSizingMarginProxy>,
    pub stressed_margin: Option<ScreenSizingMarginProxy>,
    pub liquidation_distance: Option<Decimal>,
    pub reasons: Vec<ScreenSizingReason>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScreenSizingReport {
    pub model_version: &'static str,
    pub candidate: ScreenCandidateReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_candidate: Option<ScreenArchiveReport>,
    pub scenario: ScreenEntryScenario,
    pub assumed_archive_clock: bool,
    pub disposition: ScreenSizingDisposition,
    pub unknown: Option<ScreenSizingUnknown>,
    pub reasons: Vec<ScreenSizingReason>,
    pub leverage: Decimal,
    pub spec: Option<ScreenSizingSpecProof>,
    pub capital: Option<ScreenSizingCapital>,
    pub prices: Option<ScreenSizingPrices>,
    pub fee_terms: Vec<ScreenTermProof>,
    pub tier_term: Option<ScreenTermProof>,
    pub funding: Option<ScreenSizingFunding>,
    pub loss_budget: Option<Decimal>,
    pub required_free_reserve: Option<Decimal>,
    pub required_liquidation_buffer: Option<Decimal>,
    pub minimum_quantity: Option<Decimal>,
    pub upper_quantity: Option<Decimal>,
    pub checked_quantities: u32,
    pub unassessed_higher_quantity: bool,
    pub minimum_probe: Option<ScreenSizingLot>,
    pub selected: Option<ScreenSizingLot>,
    pub next_rejected: Option<ScreenSizingLot>,
    pub execution_verified: bool,
    pub risk_verified: bool,
    pub depth_verified: bool,
    pub confirmation_eligible: bool,
}

struct Model<'a> {
    spec: &'a InstrumentSpec,
    terms: &'a TradingTerms,
    capital: &'a ScreenSizingCapital,
    row: &'a ScreenCandidateReport,
    candidate: &'a ScreenCandidatePlan,
    costs: &'a ScreenCosts,
    prices: &'a ScreenSizingPrices,
    funding: &'a ScreenSizingFunding,
    budget: Decimal,
    free_reserve: Decimal,
    liquidation_buffer: Decimal,
    minimum_quantity: Decimal,
    leverage_supported: bool,
}

fn context(
    input: ScreenSizingCandidate<'_>,
) -> Result<(&ScreenCandidateReport, &ScreenEntryScenario, bool), Error> {
    match input {
        ScreenSizingCandidate::Actual { row, scenario } => {
            if row.model_version != "F1-screen-candidate-v1"
                || scenario.registered_at_ms > row.expected_start_ms
            {
                return Err(Error::InvalidScreen);
            }
            Ok((row, scenario, false))
        }
        ScreenSizingCandidate::Archive { header, row } => {
            let scenario = header.entry_scenario.as_ref().ok_or(Error::InvalidScreen)?;
            if header.confirmation_eligible
                || row.confirmation_eligible
                || header.model_version != "F1-screen-archive-assumed-v1"
                || row.model_version != "F1-screen-archive-assumed-v1"
                || header.source_availability != crate::DatasetAvailability::RestReceipt
                || row.source_availability != crate::DatasetAvailability::RestReceipt
                || row.row.availability != crate::DatasetAvailability::RestReceipt
                || row
                    .row
                    .expected_end_ms
                    .checked_add(row.clock.decision_delay_ms)
                    != Some(row.row.decision_at_ms)
                || header.request.clock != row.clock
                || header.request.symbol != row.row.symbol
                || header.request.latency != row.row.latency
                || row.row.expected_start_ms < header.request.start_ms
                || row.row.expected_end_ms > header.request.end_exclusive_ms
                || row.row.model_version != "F1-screen-candidate-assumed-v1"
                || scenario.registered_at_ms > header.request.run_as_of_ms
            {
                return Err(Error::InvalidScreen);
            }
            Ok((&row.row, scenario, true))
        }
    }
}

fn proof<T>(v: &TermVersion<T>) -> ScreenTermProof {
    ScreenTermProof {
        revision: v.revision,
        effective_from_ms: v.effective_from_ms,
        effective_until_ms: v.effective_until_ms,
        available_at_ms: v.available_at_ms,
        source_ref: v.source_ref.clone(),
        evidence: v.evidence,
    }
}

fn supported(evidence: EvidenceKind) -> bool {
    matches!(evidence, EvidenceKind::Historical | EvidenceKind::Scenario)
}

fn valid_spec(s: &InstrumentSpec, at: u64) -> bool {
    s.contract_type == "LinearPerpetual"
        && s.status == "Trading"
        && s.quote_coin == "USDT"
        && s.settle_coin == "USDT"
        && s.launch_time_ms > 0
        && s.launch_time_ms <= at
        && s.delivery_time_ms == 0
        && s.min_price > Decimal::ZERO
        && s.max_price >= s.min_price
        && s.tick_size > Decimal::ZERO
        && s.qty_step > Decimal::ZERO
        && s.min_qty > Decimal::ZERO
        && s.min_qty.checked_rem(s.qty_step) == Some(Decimal::ZERO)
        && s.min_notional > Decimal::ZERO
        && s.max_market_qty >= s.min_qty
        && s.min_leverage > Decimal::ZERO
        && s.max_leverage >= s.min_leverage
        && s.leverage_step > Decimal::ZERO
        && (1..=1440).contains(&s.funding_interval_minutes)
        && s.upper_funding_rate >= Decimal::ZERO
        && s.lower_funding_rate <= Decimal::ZERO
        && s.upper_funding_rate < Decimal::ONE
        && s.lower_funding_rate > -Decimal::ONE
}

struct PreparedSchedule {
    fees: Vec<ScreenTermProof>,
    tier: ScreenTermProof,
    funding: ScreenSizingFunding,
}

fn schedule(
    terms: &TradingTerms,
    spec: &InstrumentSpec,
    costs: &ScreenCosts,
    decision: u64,
    end: u64,
    mark_proxy: Decimal,
) -> Result<Result<PreparedSchedule, ScreenSizingUnknown>, Error> {
    let Some(fee) = terms
        .fee_at(decision, decision)
        .filter(|v| supported(v.evidence))
    else {
        return Ok(Err(ScreenSizingUnknown::FeeTerms));
    };
    if fee.value.taker_rate != costs.open_fee_rate {
        return Ok(Err(ScreenSizingUnknown::FeeMismatch));
    }
    let Some(tier) = terms
        .tier_at(decision, decision)
        .filter(|v| supported(v.evidence))
    else {
        return Ok(Err(ScreenSizingUnknown::TierTerms));
    };
    let Some(interval) = terms
        .interval_at(decision, decision)
        .filter(|v| supported(v.evidence))
    else {
        return Ok(Err(ScreenSizingUnknown::FundingTerms));
    };
    if u32::from(interval.value.minutes) != spec.funding_interval_minutes {
        return Ok(Err(ScreenSizingUnknown::FundingTerms));
    }
    let mut fee_proofs = BTreeMap::new();
    for pair in terms.boundaries(decision, end, decision).windows(2) {
        let at = pair[0];
        let Some(fee) = terms.fee_at(at, decision).filter(|v| supported(v.evidence)) else {
            return Ok(Err(ScreenSizingUnknown::FeeTerms));
        };
        if fee.value.taker_rate > costs.close_fee_rate {
            return Ok(Err(ScreenSizingUnknown::FeeMismatch));
        }
        fee_proofs.insert(fee.revision, proof(fee));
        let Some(other_tier) = terms
            .tier_at(at, decision)
            .filter(|v| supported(v.evidence))
        else {
            return Ok(Err(ScreenSizingUnknown::TierTerms));
        };
        if other_tier.revision != tier.revision {
            return Ok(Err(ScreenSizingUnknown::TierScheduleChanges));
        }
    }
    let from = decision.checked_sub(FUZZ_MS).ok_or(Error::Arithmetic)?;
    let mut times = BTreeSet::new();
    let mut interval_proofs = BTreeMap::new();
    for pair in terms.boundaries(from, end, decision).windows(2) {
        let Some(interval) = terms
            .interval_at(pair[0], decision)
            .filter(|v| supported(v.evidence))
        else {
            return Ok(Err(ScreenSizingUnknown::FundingTerms));
        };
        interval_proofs.insert(interval.revision, proof(interval));
        let mut at = interval.value.first_at_or_after(pair[0])?;
        while at < pair[1] {
            times.insert(at);
            at = at
                .checked_add(interval.value.step_ms())
                .ok_or(Error::Arithmetic)?;
        }
    }
    Ok(Ok(PreparedSchedule {
        fees: fee_proofs.into_values().collect(),
        tier: proof(tier),
        funding: ScreenSizingFunding {
            settlement_count: times.len(),
            settlement_times_ms: times.into_iter().collect(),
            interval_terms: interval_proofs.into_values().collect(),
            from_ms: from,
            until_exclusive_ms: end,
            absolute_rate_bound: spec
                .upper_funding_rate
                .abs()
                .max(spec.lower_funding_rate.abs()),
            mark_proxy,
            assumption: "specification_rate_bound_and_max_known_proxy_marks_not_future_funding_or_price_bound",
        },
    }))
}

pub(super) fn fee(notional: Decimal, rate: Decimal) -> Result<Decimal, Error> {
    Ok(multiply(notional, rate)?.round_dp_with_strategy(18, RoundingStrategy::ToPositiveInfinity))
}

fn margin_proxy(report: MarginReport) -> ScreenSizingMarginProxy {
    ScreenSizingMarginProxy {
        model_version: report.model_version,
        mark_proxy: report.mark_price,
        status: report.status,
        boundary: report.boundary,
        entry_tier_id: report.entry_tier_id,
        mark_tier_id: report.mark_tier_id,
        maintenance_margin: report.maintenance_margin,
    }
}

fn margin_at(model: &Model<'_>, view: &LedgerView) -> Result<ScreenSizingMarginProxy, Error> {
    margin::evaluate(MarginRequest {
        mode: MarginMode::IsolatedUta20250902,
        symbol: &model.row.symbol,
        view,
        terms: model.terms,
        leverage: Decimal::ONE,
        tick_size: model.spec.tick_size,
        last_price: None,
        as_of_ms: model.row.decision_at_ms,
        max_mark_age_ms: 2_000,
    })
    .map(margin_proxy)
}

fn assess_lot(model: &Model<'_>, quantity: Decimal) -> Result<ScreenSizingLot, Error> {
    let buy = model.candidate.side == PositionSide::Long;
    let entry = multiply(quantity, model.prices.entry_proxy)?;
    let exit = multiply(quantity, model.prices.exit_proxy)?;
    let price_loss = if buy {
        sub(entry, exit)?
    } else {
        sub(exit, entry)?
    }
    .max(Decimal::ZERO);
    let open_fee = fee(entry, model.costs.open_fee_rate)?;
    let exit_fee = fee(exit, model.costs.close_fee_rate)?;
    let funding = multiply(
        multiply(
            multiply(quantity, model.funding.mark_proxy)?,
            model.funding.absolute_rate_bound,
        )?,
        Decimal::from(model.funding.settlement_count),
    )?;
    let loss = add(add(add(price_loss, open_fee)?, exit_fee)?, funding)?;
    let close_reference = if buy {
        Decimal::ZERO
    } else {
        fee(multiply(entry, Decimal::TWO)?, model.costs.close_fee_rate)?
    };
    let close_reserve = close_reference.max(exit_fee);
    let wallet = sub(model.capital.free_balance, open_fee)?;
    let free = sub(sub(wallet, entry)?, close_reserve)?;
    let free_after_reservations = sub(free, funding)?;
    let mut lot = ScreenSizingLot {
        quantity,
        entry_notional: entry,
        exit_notional: exit,
        price_loss,
        open_fee,
        exit_fee,
        funding_reserve: funding,
        total_loss: loss,
        initial_margin: entry,
        close_reserve,
        free_after_reservations,
        remaining_loss_budget: sub(model.budget, loss)?,
        current_margin: None,
        stressed_margin: None,
        liquidation_distance: None,
        reasons: vec![],
    };
    if quantity < model.minimum_quantity {
        lot.reasons.push(ScreenSizingReason::BelowMinimum);
    }
    if quantity > model.spec.max_market_qty {
        lot.reasons.push(ScreenSizingReason::AboveMarketMaximum);
    }
    if !model.leverage_supported {
        lot.reasons.push(ScreenSizingReason::LeverageUnsupported);
    }
    if loss > model.budget || loss <= Decimal::ZERO {
        lot.reasons.push(ScreenSizingReason::LossBudget);
    }
    if entry > model.capital.conservative_equity {
        lot.reasons.push(ScreenSizingReason::Nominal);
    }
    if free_after_reservations < model.free_reserve {
        lot.reasons.push(ScreenSizingReason::FreeReserve);
    }
    let mark = model.row.mark.as_ref().ok_or(Error::InvalidScreen)?;
    let mut view = LedgerView {
        wallet_balance: wallet,
        realized_pnl: Decimal::ZERO,
        fees_paid: open_fee,
        collateral: entry,
        close_reserve,
        free_balance: free,
        open_quantity: quantity,
        open_entry_notional: entry,
        unrealized_pnl: None,
        mark_equity: None,
        position_epoch: Some(1),
        side: Some(model.candidate.side),
        opening: false,
        mark: Some(LedgerMark {
            price: model.prices.mark_at_decision,
            effective_at_ms: mark.effective_at_ms,
            available_at_ms: mark.available_at_ms,
        }),
        funding_net: Decimal::ZERO,
    };
    let current = match margin_at(model, &view) {
        Ok(v) => v,
        Err(Error::MarginTierCoverage) => {
            lot.reasons.push(ScreenSizingReason::TierCoverage);
            return Ok(lot);
        }
        Err(other) => return Err(other),
    };
    if current.status != MarginStatus::WithinModel {
        lot.reasons.push(ScreenSizingReason::Margin);
    }
    match (model.candidate.side, current.boundary) {
        (PositionSide::Long, LiquidationBoundary::NoPositiveLong) => {}
        (side, LiquidationBoundary::Positive { price, .. }) => {
            let distance = match side {
                PositionSide::Long => sub(model.candidate.stop, price)?,
                PositionSide::Short => sub(price, model.candidate.stop)?,
            };
            lot.liquidation_distance = Some(distance);
            if distance <= model.liquidation_buffer {
                lot.reasons.push(ScreenSizingReason::LiquidationBuffer);
            }
        }
        (_, LiquidationBoundary::OutsideKnownTiers) => {
            lot.reasons.push(ScreenSizingReason::TierCoverage)
        }
        _ => lot.reasons.push(ScreenSizingReason::LiquidationBuffer),
    }
    lot.current_margin = Some(current);
    view.mark.as_mut().ok_or(Error::InvalidScreen)?.price = model.prices.exit_proxy;
    match margin_at(model, &view) {
        Ok(stressed) => {
            if stressed.status != MarginStatus::WithinModel {
                lot.reasons.push(ScreenSizingReason::StressMark);
            }
            if stressed.boundary == LiquidationBoundary::OutsideKnownTiers {
                lot.reasons.push(ScreenSizingReason::TierCoverage);
            }
            lot.stressed_margin = Some(stressed);
        }
        Err(Error::MarginTierCoverage) => lot.reasons.push(ScreenSizingReason::TierCoverage),
        Err(other) => return Err(other),
    }
    Ok(lot)
}

fn unknown(report: &mut ScreenSizingReport, reason: ScreenSizingUnknown) {
    report.disposition = ScreenSizingDisposition::Unknown;
    report.unknown = Some(reason);
}

fn grid(model: &Model<'_>, report: &mut ScreenSizingReport) -> Result<(), Error> {
    let probe = match assess_lot(model, model.minimum_quantity) {
        Ok(v) => v,
        Err(Error::UnsupportedMarginMode) => {
            unknown(report, ScreenSizingUnknown::UnsupportedMarginModel);
            return Ok(());
        }
        Err(other) => return Err(other),
    };
    let cost_per_step = multiply(model.prices.entry_proxy, model.spec.qty_step)?;
    let risk_per_step = multiply(
        sub(model.prices.entry_proxy, model.prices.exit_proxy)?.abs(),
        model.spec.qty_step,
    )?;
    let nominal_steps = units(model.capital.conservative_equity, cost_per_step, false)?;
    let free_steps = units(
        sub(model.capital.free_balance, model.free_reserve)?.max(Decimal::ZERO),
        cost_per_step,
        false,
    )?;
    let market_steps = units(model.spec.max_market_qty, model.spec.qty_step, false)?;
    let risk_steps = units(model.budget, risk_per_step, false)?;
    let upper = nominal_steps
        .min(free_steps)
        .min(market_steps)
        .min(risk_steps);
    let minimum_steps = units(model.minimum_quantity, model.spec.qty_step, true)?;
    report.upper_quantity = Some(multiply(upper, model.spec.qty_step)?);
    let mut steps = upper;
    let mut unknown_tier = false;
    report.disposition = ScreenSizingDisposition::SkipSize;
    if model.budget > Decimal::ZERO && model.leverage_supported {
        while steps >= minimum_steps {
            if report.checked_quantities >= MAX_CANDIDATES {
                unknown(report, ScreenSizingUnknown::GridLimit);
                break;
            }
            let q = multiply(steps, model.spec.qty_step)?;
            let lot = assess_lot(model, q)?;
            report.checked_quantities += 1;
            if lot.reasons.is_empty() {
                if report.next_rejected.is_none() {
                    let next = assess_lot(model, add(q, model.spec.qty_step)?)?;
                    if next.reasons.is_empty() {
                        return Err(Error::InvalidScreen);
                    }
                    unknown_tier |= next.reasons.contains(&ScreenSizingReason::TierCoverage);
                    report.next_rejected = Some(next);
                }
                report.disposition = ScreenSizingDisposition::ConditionalQuantity;
                report.selected = Some(lot);
                break;
            }
            unknown_tier |= lot.reasons.contains(&ScreenSizingReason::TierCoverage);
            report.next_rejected = Some(lot);
            steps = sub(steps, Decimal::ONE)?;
        }
    }
    if report.selected.is_none()
        && report.unknown.is_none()
        && (unknown_tier || probe.reasons.contains(&ScreenSizingReason::TierCoverage))
    {
        unknown(report, ScreenSizingUnknown::TierCoverage);
    }
    report.unassessed_higher_quantity = unknown_tier;
    report.minimum_probe = Some(probe);
    Ok(())
}

pub(crate) fn evaluate(input: ScreenSizingRequest<'_>) -> Result<ScreenSizingReport, Error> {
    let (row, scenario, archive) = context(input.candidate)?;
    if scenario.registered_at_ms == 0
        || !receipt(&scenario.source_ref)
        || input.terms.symbol() != row.symbol
        || row.execution_verified
    {
        return Err(Error::InvalidScreen);
    }
    let mut report = ScreenSizingReport {
        model_version: "F1-screen-reference-size-v1",
        candidate: row.clone(),
        archive_candidate: match input.candidate {
            ScreenSizingCandidate::Actual { .. } => None,
            ScreenSizingCandidate::Archive { row, .. } => Some(row.clone()),
        },
        scenario: scenario.clone(),
        assumed_archive_clock: archive,
        disposition: ScreenSizingDisposition::SkipSize,
        unknown: None,
        reasons: vec![],
        leverage: Decimal::ONE,
        spec: None,
        capital: None,
        prices: None,
        fee_terms: vec![],
        tier_term: None,
        funding: None,
        loss_budget: None,
        required_free_reserve: None,
        required_liquidation_buffer: None,
        minimum_quantity: None,
        upper_quantity: None,
        checked_quantities: 0,
        unassessed_higher_quantity: false,
        minimum_probe: None,
        selected: None,
        next_rejected: None,
        execution_verified: false,
        risk_verified: false,
        depth_verified: false,
        confirmation_eligible: false,
    };
    let Some(candidate) = &row.candidate else {
        report.reasons.push(ScreenSizingReason::NoCandidate);
        return Ok(report);
    };
    if scenario.price_model != ScreenEntryPriceModel::ReferenceProxy {
        unknown(&mut report, ScreenSizingUnknown::UnsupportedPriceModel);
        return Ok(report);
    }
    let decision = row.decision_at_ms;
    let end = candidate
        .earliest_scenario_fill_ms
        .checked_add(HOLD_MS)
        .and_then(|v| v.checked_add(FUZZ_MS + 1))
        .ok_or(Error::Arithmetic)?;
    let Some(spec) = input.spec.filter(|v| {
        v.available_at_ms <= decision
            && v.effective_from_ms <= decision
            && end <= v.effective_until_ms
            && supported(v.evidence)
    }) else {
        unknown(&mut report, ScreenSizingUnknown::SpecUnavailable);
        return Ok(report);
    };
    let s = &spec.value;
    if spec.revision == 0
        || spec.available_at_ms == 0
        || spec.effective_from_ms == 0
        || !receipt(&spec.source_ref)
        || s.symbol != row.symbol
        || !valid_spec(s, decision)
    {
        return Err(Error::InvalidScreen);
    }
    report.spec = Some(ScreenSizingSpecProof {
        term: proof(spec),
        tick_size: s.tick_size,
        quantity_step: s.qty_step,
        minimum_quantity: s.min_qty,
        minimum_notional: s.min_notional,
        maximum_market_quantity: s.max_market_qty,
        minimum_price: s.min_price,
        maximum_price: s.max_price,
        minimum_leverage: s.min_leverage,
        maximum_leverage: s.max_leverage,
        leverage_step: s.leverage_step,
        funding_interval_minutes: s.funding_interval_minutes,
        upper_funding_rate: s.upper_funding_rate,
        lower_funding_rate: s.lower_funding_rate,
    });
    let Some(capital) = input.capital.filter(|v| {
        v.effective_at_ms == decision
            && v.available_at_ms == decision
            && v.day_start_ms == decision / 86_400_000 * 86_400_000
            && v.day_start_available_ms >= v.day_start_ms
            && v.day_start_available_ms <= decision
    }) else {
        unknown(&mut report, ScreenSizingUnknown::CapitalUnavailable);
        return Ok(report);
    };
    if capital.available_at_ms == 0
        || !receipt(&capital.source_ref)
        || capital.conservative_equity < Decimal::ZERO
        || capital.day_start_equity < Decimal::ZERO
        || capital.free_balance < Decimal::ZERO
        || capital.free_balance > capital.conservative_equity
    {
        return Err(Error::InvalidScreen);
    }
    report.capital = Some(capital.clone());
    let Some(costs) = costs_at(row.costs.as_ref(), decision)? else {
        unknown(&mut report, ScreenSizingUnknown::CostsUnavailable);
        return Ok(report);
    };
    let mark = row.mark.as_ref().ok_or(Error::InvalidScreen)?;
    let contract = row.contract.as_ref().ok_or(Error::InvalidScreen)?;
    let trend = row.trend.as_ref().ok_or(Error::InvalidScreen)?;
    let latency = match row.latency {
        super::ScreenLatency::Ms250 => 250,
        super::ScreenLatency::Ms750 => 750,
        super::ScreenLatency::Ms2000 => 2000,
    };
    if row.skip.is_some()
        || row.exposure != TrendExposure::Flat
        || candidate.decision_at_ms != decision
        || candidate.signal_effective_ms != row.expected_end_ms
        || row.expected_end_ms != contract.effective_at_ms
        || candidate.signal_available_ms != contract.available_at_ms
        || mark.effective_at_ms != row.expected_end_ms
        || contract.available_at_ms < contract.effective_at_ms
        || mark.available_at_ms < mark.effective_at_ms
        || contract.available_at_ms > decision
        || mark.available_at_ms > decision
        || decision.checked_add(latency) != Some(candidate.earliest_scenario_fill_ms)
        || candidate.signal_effective_ms.checked_add(2000) != Some(candidate.entry_deadline_ms)
        || candidate.earliest_scenario_fill_ms >= candidate.entry_deadline_ms
        || trend.candidate != Some(candidate.side)
        || trend.average_true_range != Some(candidate.average_true_range)
        || candidate.average_true_range <= Decimal::ZERO
        || candidate.reference_proxy != contract.close
        || costs.tick_size != s.tick_size
        || stop_level(
            candidate.reference_proxy,
            candidate.average_true_range,
            s.tick_size,
            candidate.side,
        )? != Some(candidate.stop)
        || mark.close <= Decimal::ZERO
        || stop_crossed(candidate.side, mark.close, candidate.stop)
    {
        return Err(Error::InvalidScreen);
    }
    let buy = candidate.side == PositionSide::Long;
    let entry_proxy = adverse_price(
        candidate.reference_proxy,
        costs.adverse_fraction,
        s.tick_size,
        buy,
    )?;
    let exit_proxy = adverse_price(candidate.stop, costs.adverse_fraction, s.tick_size, !buy)?;
    let entry_limit = entry_limit_price(candidate.reference_proxy, s.tick_size, buy)?;
    let funding_stress_mark_proxy = entry_proxy
        .max(exit_proxy)
        .max(mark.close)
        .max(candidate.reference_proxy)
        .max(candidate.stop);
    let prices = ScreenSizingPrices {
        reference: candidate.reference_proxy,
        entry_proxy,
        entry_limit,
        exit_proxy,
        stop: candidate.stop,
        mark_at_decision: mark.close,
        adverse_fraction: costs.adverse_fraction,
        funding_stress_mark_proxy,
    };
    report.prices = Some(prices.clone());
    if [
        entry_proxy,
        exit_proxy,
        entry_limit,
        candidate.reference_proxy,
        candidate.stop,
    ]
    .iter()
    .any(|v| *v < s.min_price || *v > s.max_price)
    {
        report.reasons.push(ScreenSizingReason::PriceRange);
        return Ok(report);
    }
    if (buy && entry_proxy > entry_limit) || (!buy && entry_proxy < entry_limit) {
        report.reasons.push(ScreenSizingReason::EntryLimit);
        return Ok(report);
    }
    if stop_crossed(candidate.side, entry_proxy, candidate.stop)
        || (buy && exit_proxy >= entry_proxy)
        || (!buy && exit_proxy <= entry_proxy)
    {
        report.reasons.push(ScreenSizingReason::InvalidRiskGeometry);
        return Ok(report);
    }
    let PreparedSchedule {
        fees,
        tier,
        funding,
    } = match schedule(
        input.terms,
        s,
        &costs,
        decision,
        end,
        funding_stress_mark_proxy,
    )? {
        Ok(v) => v,
        Err(reason) => {
            unknown(&mut report, reason);
            return Ok(report);
        }
    };
    report.fee_terms = fees;
    report.tier_term = Some(tier);
    report.funding = Some(funding.clone());
    let budget = multiply(
        capital.conservative_equity.min(capital.day_start_equity),
        Decimal::new(25, 4),
    )?;
    let free_reserve = multiply(capital.conservative_equity, Decimal::new(2, 1))?;
    let liquidation_buffer = multiply(candidate.average_true_range, Decimal::TWO)?
        .max(multiply(candidate.reference_proxy, Decimal::new(2, 2))?);
    let minimum_price = entry_proxy.min(exit_proxy).min(candidate.reference_proxy);
    let minimum_quantity = s.min_qty.max(multiply(
        units(s.min_notional, multiply(minimum_price, s.qty_step)?, true)?,
        s.qty_step,
    )?);
    let leverage_supported = s.min_leverage <= Decimal::ONE
        && s.max_leverage >= Decimal::ONE
        && sub(Decimal::ONE, s.min_leverage)?.checked_rem(s.leverage_step) == Some(Decimal::ZERO);
    report.loss_budget = Some(budget);
    report.required_free_reserve = Some(free_reserve);
    report.required_liquidation_buffer = Some(liquidation_buffer);
    report.minimum_quantity = Some(minimum_quantity);
    let model = Model {
        spec: s,
        terms: input.terms,
        capital,
        row,
        candidate,
        costs: &costs,
        prices: &prices,
        funding: &funding,
        budget,
        free_reserve,
        liquidation_buffer,
        minimum_quantity,
        leverage_supported,
    };
    grid(&model, &mut report)?;
    Ok(report)
}
