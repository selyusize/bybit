use crate::simulation::entity::sizing_scenario::{Conversion, Instrument, Loss, Scenario};
use rust_decimal::Decimal;
use serde::Serialize;

pub(crate) struct Command {
    pub scenario: Scenario,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    NoBalance,
    BelowMinQty,
    BelowMinNotional,
    MinimumExceedsMarketMaximum,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    CandidateBeforeMargin,
    Skipped,
}

#[derive(Debug, Serialize)]
pub(crate) struct InstrumentResult {
    #[serde(flatten)]
    pub instrument: Instrument,
    pub minimum_required_qty: Decimal,
    pub minimum_required_notional: Decimal,
    pub minimum_estimated_loss_usdt: Decimal,
    pub required_capital_usdt: Option<Decimal>,
    pub required_capital_rub: Option<Decimal>,
    pub rounded_qty: Decimal,
    pub rounded_notional: Decimal,
    pub rounded_estimated_loss_usdt: Decimal,
    pub candidate_qty: Decimal,
    pub status: Status,
    pub reasons: Vec<Reason>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Case {
    pub capital_rub: Decimal,
    pub rub_per_usdt: Decimal,
    pub modeled_conversion_cost_rub: Decimal,
    pub net_rub: Decimal,
    pub balance_usdt: Decimal,
    pub risk_budget_usdt: Decimal,
    pub candidate_count: usize,
    pub instruments: Vec<InstrumentResult>,
}

#[derive(Debug, Serialize)]
pub struct SizingReport {
    pub(crate) kind: &'static str,
    pub(crate) risk_fraction: Decimal,
    pub(crate) loss_fraction: Decimal,
    pub(crate) conversion: Conversion,
    pub(crate) loss: Loss,
    pub(crate) scenarios: Vec<Case>,
}
