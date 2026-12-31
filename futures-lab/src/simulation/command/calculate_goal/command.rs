use crate::simulation::entity::goal_scenario::Scenario;
use rust_decimal::Decimal;
use serde::Serialize;

pub(crate) struct Command {
    pub scenario: Scenario,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub kind: &'static str,
    #[serde(with = "rust_decimal::serde::str")]
    pub initial_rub: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub weekly_return_percent: Decimal,
    pub weeks: u32,
    pub ending_rub: String,
}
