use super::Command;
use crate::{
    Error,
    simulation::{
        entity::lot_cost::{FundingBasis, LotCostReport, evaluate},
        service::history_coverage::funding,
    },
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<LotCostReport, Error> {
        let input = command.input;
        let history = match input.funding_basis {
            FundingBasis::Historical(history) => Some(history),
            FundingBasis::SpecificationBound => None,
        };
        let coverage = funding(history, &input.spec.symbol, input.as_of_ms)?;
        evaluate(input, coverage.range, &coverage.records)
    }
}
