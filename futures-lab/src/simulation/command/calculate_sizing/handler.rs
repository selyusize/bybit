use super::{Case, Command, InstrumentResult, Reason, SizingReport, Status};
use crate::{
    Error,
    simulation::service::sizing_decimal::{multiply, units},
};
use rust_decimal::Decimal;
use std::collections::BTreeSet;

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command) -> Result<SizingReport, Error> {
        let scenario = command.scenario;
        let capital_limit = Decimal::from(1_000_000_000);
        let value_limit = Decimal::from(1_000_000);
        let qty_limit = Decimal::from(100_000);
        let risk_fraction = Decimal::new(25, 4);
        let usdt_unit = Decimal::new(1, 8);
        let rub_cent = Decimal::new(1, 2);
        if scenario.capitals_rub.is_empty()
            || scenario.capitals_rub.len() > 32
            || scenario.rates_rub_per_usdt.is_empty()
            || scenario.rates_rub_per_usdt.len() > 16
            || scenario.instruments.is_empty()
            || scenario.instruments.len() > 2
        {
            return Err(Error::InvalidSizingScenario);
        }
        let mut capitals = BTreeSet::new();
        for &capital in &scenario.capitals_rub {
            if capital <= Decimal::ZERO
                || capital > capital_limit
                || capital.scale() > 2
                || !capitals.insert(capital)
            {
                return Err(Error::InvalidSizingScenario);
            }
        }
        let mut rates = BTreeSet::new();
        for &rate in &scenario.rates_rub_per_usdt {
            if rate < Decimal::ONE || rate > value_limit || rate.scale() > 6 || !rates.insert(rate)
            {
                return Err(Error::InvalidSizingScenario);
            }
        }
        let conversion = scenario.conversion;
        if conversion.fixed_fee_rub < Decimal::ZERO
            || conversion.fixed_fee_rub > capital_limit
            || conversion.fixed_fee_rub.scale() > 2
            || conversion.variable_fee_fraction < Decimal::ZERO
            || conversion.variable_fee_fraction >= Decimal::ONE
            || conversion.variable_fee_fraction.scale() > 6
        {
            return Err(Error::InvalidSizingScenario);
        }
        let retained_fraction = Decimal::ONE - conversion.variable_fee_fraction;
        let loss = scenario.loss;
        let fractions = [
            loss.stop_fraction,
            loss.round_trip_fee_fraction,
            loss.other_cost_fraction,
            loss.funding_reserve_fraction,
        ];
        if loss.stop_fraction <= Decimal::ZERO
            || fractions.into_iter().any(|fraction| {
                fraction < Decimal::ZERO || fraction > Decimal::ONE || fraction.scale() > 6
            })
        {
            return Err(Error::InvalidSizingScenario);
        }
        let loss_fraction: Decimal = fractions.into_iter().sum();
        if loss_fraction > Decimal::ONE {
            return Err(Error::InvalidSizingScenario);
        }
        let mut symbols = BTreeSet::new();
        for instrument in &scenario.instruments {
            if !matches!(instrument.symbol.as_str(), "BTCUSDT" | "ETHUSDT")
                || !symbols.insert(instrument.symbol.as_str())
                || [instrument.mark_price, instrument.min_notional]
                    .into_iter()
                    .any(|value| value <= Decimal::ZERO || value > value_limit || value.scale() > 6)
                || [
                    instrument.min_qty,
                    instrument.qty_step,
                    instrument.max_market_qty,
                ]
                .into_iter()
                .any(|value| value <= Decimal::ZERO || value > qty_limit || value.scale() > 6)
                || instrument.min_qty.checked_rem(instrument.qty_step) != Some(Decimal::ZERO)
                || instrument.max_market_qty.checked_rem(instrument.qty_step) != Some(Decimal::ZERO)
                || instrument.max_market_qty < instrument.min_qty
            {
                return Err(Error::InvalidSizingScenario);
            }
        }
        let mut scenarios = Vec::new();
        for capital_rub in capitals {
            let modeled_conversion_cost_rub =
                multiply(capital_rub, conversion.variable_fee_fraction)?
                    .checked_add(conversion.fixed_fee_rub)
                    .ok_or(Error::Arithmetic)?;
            let net_rub = capital_rub
                .checked_sub(modeled_conversion_cost_rub)
                .ok_or(Error::Arithmetic)?
                .max(Decimal::ZERO);
            for &rub_per_usdt in &rates {
                let balance_usdt = multiply(
                    units(net_rub, multiply(rub_per_usdt, usdt_unit)?, false)?,
                    usdt_unit,
                )?;
                let risk_budget_usdt = multiply(balance_usdt, risk_fraction)?;
                let mut instruments = Vec::new();
                let mut candidate_count = 0;
                for instrument in &scenario.instruments {
                    let step_notional = multiply(instrument.qty_step, instrument.mark_price)?;
                    let step_loss = multiply(step_notional, loss_fraction)?;
                    let max_steps = units(balance_usdt, step_notional, false)?
                        .min(units(risk_budget_usdt, step_loss, false)?)
                        .min(units(
                            instrument.max_market_qty,
                            instrument.qty_step,
                            false,
                        )?);
                    let rounded_qty = multiply(max_steps, instrument.qty_step)?;
                    let rounded_notional = multiply(rounded_qty, instrument.mark_price)?;
                    let rounded_estimated_loss_usdt = multiply(rounded_notional, loss_fraction)?;
                    if rounded_notional > balance_usdt
                        || rounded_estimated_loss_usdt > risk_budget_usdt
                        || rounded_qty > instrument.max_market_qty
                    {
                        return Err(Error::Arithmetic);
                    }
                    let minimum_steps = units(instrument.min_qty, instrument.qty_step, true)?
                        .max(units(instrument.min_notional, step_notional, true)?);
                    let minimum_required_qty = multiply(minimum_steps, instrument.qty_step)?;
                    let minimum_required_notional =
                        multiply(minimum_required_qty, instrument.mark_price)?;
                    let minimum_estimated_loss_usdt =
                        multiply(minimum_required_notional, loss_fraction)?;
                    let (required_capital_usdt, required_capital_rub) =
                        if minimum_required_qty > instrument.max_market_qty {
                            (None, None)
                        } else {
                            let needed_for_risk = multiply(
                                units(
                                    minimum_estimated_loss_usdt,
                                    multiply(risk_fraction, usdt_unit)?,
                                    true,
                                )?,
                                usdt_unit,
                            )?;
                            let needed_for_notional = multiply(
                                units(minimum_required_notional, usdt_unit, true)?,
                                usdt_unit,
                            )?;
                            let usdt = needed_for_risk.max(needed_for_notional);
                            let gross = multiply(usdt, rub_per_usdt)?
                                .checked_add(conversion.fixed_fee_rub)
                                .ok_or(Error::Arithmetic)?;
                            let rub = multiply(
                                units(gross, multiply(retained_fraction, rub_cent)?, true)?,
                                rub_cent,
                            )?;
                            (Some(usdt), Some(rub))
                        };
                    let mut reasons = Vec::new();
                    if balance_usdt == Decimal::ZERO {
                        reasons.push(Reason::NoBalance);
                    }
                    if rounded_qty < instrument.min_qty {
                        reasons.push(Reason::BelowMinQty);
                    }
                    if rounded_notional < instrument.min_notional {
                        reasons.push(Reason::BelowMinNotional);
                    }
                    if minimum_required_qty > instrument.max_market_qty {
                        reasons.push(Reason::MinimumExceedsMarketMaximum);
                    }
                    let (status, candidate_qty) = if reasons.is_empty() {
                        candidate_count += 1;
                        (Status::CandidateBeforeMargin, rounded_qty)
                    } else {
                        (Status::Skipped, Decimal::ZERO)
                    };
                    instruments.push(InstrumentResult {
                        instrument: instrument.clone(),
                        minimum_required_qty,
                        minimum_required_notional,
                        minimum_estimated_loss_usdt,
                        required_capital_usdt,
                        required_capital_rub,
                        rounded_qty,
                        rounded_notional,
                        rounded_estimated_loss_usdt,
                        candidate_qty,
                        status,
                        reasons,
                    });
                }
                scenarios.push(Case {
                    capital_rub,
                    rub_per_usdt,
                    modeled_conversion_cost_rub,
                    net_rub,
                    balance_usdt,
                    risk_budget_usdt,
                    candidate_count,
                    instruments,
                });
            }
        }
        Ok(SizingReport {
            kind: "sizing_scenario_only",
            risk_fraction,
            loss_fraction,
            conversion,
            loss,
            scenarios,
        })
    }
}
