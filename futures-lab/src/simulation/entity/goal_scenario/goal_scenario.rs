use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scenario {
    #[serde(with = "rust_decimal::serde::str")]
    pub initial_rub: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub weekly_return_percent: Decimal,
    pub weeks: u32,
}
