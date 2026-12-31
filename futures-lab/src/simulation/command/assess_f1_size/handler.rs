use super::Command;
use crate::{
    Error,
    simulation::{
        entity::{
            f1_size::{F1SizingReport, evaluate},
            lot_cost::{FundingBasis, prepare},
        },
        service::history_coverage::funding,
    },
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<F1SizingReport, Error> {
        let input = command.input;
        let history = match input.lot.funding_basis {
            FundingBasis::Historical(history) => Some(history),
            FundingBasis::SpecificationBound => None,
        };
        let coverage = funding(history, &input.lot.spec.symbol, input.lot.as_of_ms)?;
        let prepared = prepare(input.lot, coverage.range, &coverage.records)?;
        evaluate(input, &prepared)
    }
}
