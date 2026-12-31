use super::{Command, Report};
use crate::Error;
use rust_decimal::{Decimal, RoundingStrategy};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command) -> Result<Report, Error> {
        let scenario = command.scenario;
        if scenario.initial_rub <= Decimal::ZERO || scenario.initial_rub.scale() > 2 {
            return Err(Error::InvalidCapital);
        }
        let hundred = Decimal::from(100);
        if scenario.weekly_return_percent < -hundred || scenario.weekly_return_percent.scale() > 6 {
            return Err(Error::InvalidReturn);
        }
        if scenario.weeks > 52 {
            return Err(Error::InvalidWeeks);
        }
        let multiplier = scenario
            .weekly_return_percent
            .checked_div(hundred)
            .and_then(|rate| Decimal::ONE.checked_add(rate))
            .ok_or(Error::Arithmetic)?;
        let mut ending = scenario.initial_rub;
        for _ in 0..scenario.weeks {
            ending = ending.checked_mul(multiplier).ok_or(Error::Arithmetic)?;
        }
        let ending = ending.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        Ok(Report {
            kind: "scenario_only",
            initial_rub: scenario.initial_rub,
            weekly_return_percent: scenario.weekly_return_percent,
            weeks: scenario.weeks,
            ending_rub: format!("{ending:.2}"),
        })
    }
}
