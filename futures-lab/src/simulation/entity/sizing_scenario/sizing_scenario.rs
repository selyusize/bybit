use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scenario {
    pub capitals_rub: Vec<Decimal>,
    pub rates_rub_per_usdt: Vec<Decimal>,
    pub conversion: Conversion,
    pub loss: Loss,
    pub instruments: Vec<Instrument>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Conversion {
    #[serde(with = "rust_decimal::serde::str")]
    pub fixed_fee_rub: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub variable_fee_fraction: Decimal,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Loss {
    #[serde(with = "rust_decimal::serde::str")]
    pub stop_fraction: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub round_trip_fee_fraction: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub other_cost_fraction: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub funding_reserve_fraction: Decimal,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Instrument {
    pub symbol: String,
    #[serde(with = "rust_decimal::serde::str")]
    pub mark_price: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub min_qty: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub qty_step: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub min_notional: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub max_market_qty: Decimal,
}
