use crate::{
    Error,
    simulation::entity::{
        decimal_grid::{multiply, units},
        ledger::{LedgerMark, LedgerView, PositionSide},
        lot_cost::{LotCostReport, LotCostRequest, PreparedCost, add, sub},
        margin::{
            self, LiquidationBoundary, MarginMode, MarginReport, MarginRequest, MarginStatus,
        },
        protection::stop_level,
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;

const MAX_CANDIDATES: u32 = 100_000;

#[derive(Clone, Copy)]
pub struct F1SizingRequest<'a> {
    pub lot: LotCostRequest<'a>,
    pub volatility: Decimal,
    pub conservative_equity: Decimal,
    pub day_start_equity: Decimal,
    pub free_balance: Decimal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GridReason {
    LotCost,
    LossBudget,
    Nominal,
    FreeReserve,
    LeverageUnsupported,
    TierCoverage,
    Margin,
    LiquidationBuffer,
    StressMark,
}

#[derive(Debug, Serialize)]
pub struct GridCandidate {
    pub cost: LotCostReport,
    pub reasons: Vec<GridReason>,
    pub entry_minimum_quantity: Option<Decimal>,
    pub exit_minimum_quantity: Option<Decimal>,
    pub loss_with_fee_rounding: Option<Decimal>,
    pub initial_margin: Option<Decimal>,
    pub opening_fee: Option<Decimal>,
    pub close_reserve: Option<Decimal>,
    pub free_after_reservations: Option<Decimal>,
    pub remaining_loss_budget: Option<Decimal>,
    pub adverse_mark_scenario: Option<Decimal>,
    pub liquidation_distance: Option<Decimal>,
    pub current_margin: Option<MarginReport>,
    pub stressed_margin: Option<MarginReport>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GridDisposition {
    ScenarioCandidate,
    SkipSize,
}

#[derive(Debug, Serialize)]
pub struct F1SizingReport {
    pub model_version: &'static str,
    pub disposition: GridDisposition,
    pub leverage: Decimal,
    pub conservative_equity: Decimal,
    pub day_start_equity: Decimal,
    pub free_balance: Decimal,
    pub volatility: Decimal,
    pub loss_budget: Decimal,
    pub required_free_reserve: Decimal,
    pub required_liquidation_buffer: Decimal,
    pub entry_price_lower_bound: Decimal,
    pub nominal_quantity_bound: Decimal,
    pub free_quantity_bound: Decimal,
    pub depth_quantity_bound: Decimal,
    pub market_quantity_bound: Decimal,
    pub upper_quantity: Decimal,
    pub checked_quantities: u32,
    pub minimum_probe: GridCandidate,
    pub selected: Option<GridCandidate>,
    pub next_rejected: Option<GridCandidate>,
}

struct Limits {
    budget: Decimal,
    free: Decimal,
    buffer: Decimal,
    leverage_supported: bool,
}

fn rounded_fee(amount: Decimal) -> Decimal {
    amount.round_dp_with_strategy(18, RoundingStrategy::ToPositiveInfinity)
}

fn margin_at(input: F1SizingRequest<'_>, view: &LedgerView) -> Result<MarginReport, Error> {
    margin::evaluate(MarginRequest {
        mode: MarginMode::IsolatedUta20250902,
        symbol: &input.lot.spec.symbol,
        view,
        terms: input.lot.terms,
        leverage: Decimal::ONE,
        tick_size: input.lot.spec.tick_size,
        last_price: None,
        as_of_ms: input.lot.as_of_ms,
        max_mark_age_ms: input.lot.max_quote_age_ms,
    })
}

fn minimum_quantity(price: Decimal, input: F1SizingRequest<'_>) -> Result<Decimal, Error> {
    let spec = input.lot.spec;
    let steps = units(spec.min_notional, multiply(price, spec.qty_step)?, true)?;
    Ok(multiply(steps, spec.qty_step)?.max(spec.min_qty))
}

fn candidate(
    input: F1SizingRequest<'_>,
    limits: &Limits,
    cost: LotCostReport,
) -> Result<GridCandidate, Error> {
    let mut result = GridCandidate {
        entry_minimum_quantity: cost
            .entry_minimum_price
            .map(|price| minimum_quantity(price.min(input.lot.reference_price), input))
            .transpose()?,
        exit_minimum_quantity: cost
            .exit_minimum_price
            .map(|price| minimum_quantity(price, input))
            .transpose()?,
        cost,
        reasons: Vec::new(),
        loss_with_fee_rounding: None,
        initial_margin: None,
        opening_fee: None,
        close_reserve: None,
        free_after_reservations: None,
        remaining_loss_budget: None,
        adverse_mark_scenario: None,
        liquidation_distance: None,
        current_margin: None,
        stressed_margin: None,
    };
    if !result.cost.reasons.is_empty() {
        result.reasons.push(GridReason::LotCost);
    }
    if !limits.leverage_supported {
        result.reasons.push(GridReason::LeverageUnsupported);
    }
    let (Some(entry), Some(exit), Some(open_fee), Some(exit_fee), Some(funding), Some(price_loss)) = (
        result.cost.entry_notional,
        result.cost.exit_bad,
        result.cost.fee_open,
        result.cost.fee_close,
        result.cost.funding_reserve,
        result.cost.price_loss,
    ) else {
        return Ok(result);
    };

    let open = rounded_fee(open_fee);
    let exit_fee = rounded_fee(exit_fee);
    let loss = add(add(add(price_loss, open)?, exit_fee)?, funding)?;
    let close_reference = match input.lot.side {
        PositionSide::Long => Decimal::ZERO,
        PositionSide::Short => rounded_fee(multiply(
            multiply(entry, Decimal::TWO)?,
            result.cost.taker_fee,
        )?),
    };
    let close = close_reference.max(exit_fee);
    let wallet = sub(input.free_balance, open)?;
    let free = sub(sub(wallet, entry)?, close)?;
    let available_after = sub(free, funding)?;
    result.loss_with_fee_rounding = Some(loss);
    result.initial_margin = Some(entry);
    result.opening_fee = Some(open);
    result.close_reserve = Some(close);
    result.free_after_reservations = Some(available_after);
    result.remaining_loss_budget = Some(sub(limits.budget, loss)?);
    if loss > limits.budget || loss <= Decimal::ZERO {
        result.reasons.push(GridReason::LossBudget);
    }
    if entry > input.conservative_equity {
        result.reasons.push(GridReason::Nominal);
    }
    if available_after < limits.free {
        result.reasons.push(GridReason::FreeReserve);
    }

    let lot = input.lot;
    let mut view = LedgerView {
        wallet_balance: wallet,
        realized_pnl: Decimal::ZERO,
        fees_paid: open,
        collateral: entry,
        close_reserve: close,
        free_balance: free,
        open_quantity: result.cost.quantity,
        open_entry_notional: entry,
        unrealized_pnl: None,
        mark_equity: None,
        position_epoch: Some(1),
        side: Some(lot.side),
        opening: false,
        mark: Some(LedgerMark {
            price: lot.mark.price,
            effective_at_ms: lot.mark.effective_at_ms,
            available_at_ms: lot.mark.available_at_ms,
        }),
        funding_net: Decimal::ZERO,
    };
    let current = match margin_at(input, &view) {
        Ok(value) => value,
        Err(Error::MarginTierCoverage) => {
            result.reasons.push(GridReason::TierCoverage);
            return Ok(result);
        }
        Err(other) => return Err(other),
    };
    if current.status != MarginStatus::WithinModel {
        result.reasons.push(GridReason::Margin);
    }
    match (lot.side, current.boundary) {
        (PositionSide::Long, LiquidationBoundary::NoPositiveLong) => {}
        (side, LiquidationBoundary::Positive { price, .. }) => {
            let distance = match side {
                PositionSide::Long => sub(lot.stop_price, price)?,
                PositionSide::Short => sub(price, lot.stop_price)?,
            };
            result.liquidation_distance = Some(distance);
            if distance <= limits.buffer {
                result.reasons.push(GridReason::LiquidationBuffer);
            }
        }
        _ => result.reasons.push(GridReason::LiquidationBuffer),
    }
    result.current_margin = Some(current);

    // A counterfactual adverse mark, not a received mark or executed exit.
    // Includes both the extra stop shift and the adverse book/mark deviation.
    let stress_delta = multiply(lot.stop_price, result.cost.adverse_fraction)?;
    let adverse_mark = match lot.side {
        PositionSide::Long => sub(lot.stop_price, stress_delta)?.min(exit),
        PositionSide::Short => add(lot.stop_price, stress_delta)?.max(exit),
    };
    result.adverse_mark_scenario = Some(adverse_mark);
    if adverse_mark <= Decimal::ZERO {
        result.reasons.push(GridReason::StressMark);
        return Ok(result);
    }
    view.mark.as_mut().ok_or(Error::InvalidF1Size)?.price = adverse_mark;
    match margin_at(input, &view) {
        Ok(stressed) => {
            if stressed.status != MarginStatus::WithinModel {
                result.reasons.push(GridReason::StressMark);
            }
            result.stressed_margin = Some(stressed);
        }
        Err(Error::MarginTierCoverage) => result.reasons.push(GridReason::StressMark),
        Err(other) => return Err(other),
    }
    Ok(result)
}

pub(crate) fn evaluate(
    input: F1SizingRequest<'_>,
    prepared: &PreparedCost<'_>,
) -> Result<F1SizingReport, Error> {
    let lot = input.lot;
    let spec = lot.spec;
    if input.volatility <= Decimal::ZERO
        || stop_level(
            lot.reference_price,
            input.volatility,
            spec.tick_size,
            lot.side,
        )? != Some(lot.stop_price)
        || spec.min_leverage <= Decimal::ZERO
        || spec.max_leverage < spec.min_leverage
        || spec.leverage_step <= Decimal::ZERO
    {
        return Err(Error::InvalidF1Size);
    }
    if lot.terms.tier_at(lot.as_of_ms, lot.as_of_ms).is_none() {
        return Err(Error::MarginTerms);
    }
    let equity = input.conservative_equity.max(Decimal::ZERO);
    let budget = multiply(
        equity.min(input.day_start_equity.max(Decimal::ZERO)),
        Decimal::new(25, 4),
    )?;
    let free = multiply(equity, Decimal::new(2, 1))?;
    let buffer = multiply(input.volatility, Decimal::TWO)?
        .max(multiply(lot.reference_price, Decimal::new(2, 2))?);
    let leverage_supported = spec.min_leverage <= Decimal::ONE
        && spec.max_leverage >= Decimal::ONE
        && sub(Decimal::ONE, spec.min_leverage)?.checked_rem(spec.leverage_step)
            == Some(Decimal::ZERO);
    let limits = Limits {
        budget,
        free,
        buffer,
        leverage_supported,
    };
    let probe = candidate(input, &limits, prepared.evaluate(spec.min_qty)?)?;

    // Each admitted stressed entry is no cheaper than this bound, even for
    // short VWAP across worse levels. One-times collateral alone costs that much.
    let lower_price = match lot.side {
        PositionSide::Long => lot.book.asks[0].price,
        PositionSide::Short => spec
            .min_price
            .max(multiply(lot.reference_price, Decimal::new(998, 3))?),
    };
    let cost_per_step = multiply(lower_price, spec.qty_step)?;
    let nominal_steps = units(equity, cost_per_step, false)?;
    let free_steps = units(
        sub(input.free_balance, free)?.max(Decimal::ZERO),
        cost_per_step,
        false,
    )?;
    let depth_steps = units(
        probe.cost.entry_depth.min(probe.cost.exit_depth),
        spec.qty_step,
        false,
    )?;
    let market_steps = units(spec.max_market_qty, spec.qty_step, false)?;
    let upper_steps = nominal_steps
        .min(free_steps)
        .min(depth_steps)
        .min(market_steps);
    let min_steps = units(spec.min_qty, spec.qty_step, true)?;
    let mut steps = upper_steps;
    let mut checked = 0;
    let mut selected = None;
    let mut next_rejected = None;
    if budget > Decimal::ZERO && leverage_supported {
        while steps >= min_steps {
            if checked >= MAX_CANDIDATES {
                return Err(Error::F1GridLimit);
            }
            let quantity = multiply(steps, spec.qty_step)?;
            let attempt = candidate(input, &limits, prepared.evaluate(quantity)?)?;
            checked += 1;
            if attempt.reasons.is_empty() {
                if next_rejected.is_none() {
                    let neighbor = candidate(
                        input,
                        &limits,
                        prepared.evaluate(add(quantity, spec.qty_step)?)?,
                    )?;
                    if neighbor.reasons.is_empty() {
                        return Err(Error::InvalidF1Size);
                    }
                    next_rejected = Some(neighbor);
                }
                selected = Some(attempt);
                break;
            }
            next_rejected = Some(attempt);
            steps = sub(steps, Decimal::ONE)?;
        }
    }
    Ok(F1SizingReport {
        model_version: "F1-001-size-v1",
        disposition: if selected.is_some() {
            GridDisposition::ScenarioCandidate
        } else {
            GridDisposition::SkipSize
        },
        leverage: Decimal::ONE,
        conservative_equity: input.conservative_equity,
        day_start_equity: input.day_start_equity,
        free_balance: input.free_balance,
        volatility: input.volatility,
        loss_budget: budget,
        required_free_reserve: free,
        required_liquidation_buffer: buffer,
        entry_price_lower_bound: lower_price,
        nominal_quantity_bound: multiply(nominal_steps, spec.qty_step)?,
        free_quantity_bound: multiply(free_steps, spec.qty_step)?,
        depth_quantity_bound: multiply(depth_steps, spec.qty_step)?,
        market_quantity_bound: spec.max_market_qty,
        upper_quantity: multiply(upper_steps, spec.qty_step)?,
        checked_quantities: checked,
        minimum_probe: probe,
        selected,
        next_rejected,
    })
}
