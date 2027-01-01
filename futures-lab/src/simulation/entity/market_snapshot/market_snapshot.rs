use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct Stamp {
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub raw_sha256: String,
    pub receipt: String,
}

#[derive(Debug)]
pub(crate) struct Observed<T> {
    pub category: String,
    pub stamp: Stamp,
    pub value: T,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentSpec {
    pub symbol: String,
    pub contract_type: String,
    pub status: String,
    pub quote_coin: String,
    pub settle_coin: String,
    pub launch_time_ms: u64,
    pub delivery_time_ms: u64,
    pub min_price: Decimal,
    pub max_price: Decimal,
    pub tick_size: Decimal,
    pub min_qty: Decimal,
    pub qty_step: Decimal,
    pub min_notional: Decimal,
    pub max_market_qty: Decimal,
    pub min_leverage: Decimal,
    pub max_leverage: Decimal,
    pub leverage_step: Decimal,
    pub funding_interval_minutes: u32,
    pub upper_funding_rate: Decimal,
    pub lower_funding_rate: Decimal,
}

#[derive(Debug, Serialize)]
pub struct Ticker {
    pub symbol: String,
    pub last_price: Decimal,
    pub mark_price: Decimal,
    pub index_price: Decimal,
    pub bid_price: Decimal,
    pub ask_price: Decimal,
    pub bid_qty: Decimal,
    pub ask_qty: Decimal,
    pub estimated_funding_rate: Decimal,
    pub next_funding_time_ms: u64,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RiskTier {
    pub id: u64,
    pub symbol: String,
    pub limit_notional: Decimal,
    pub maintenance_margin_percent: Decimal,
    pub initial_margin_percent: Decimal,
    pub lowest: bool,
    pub max_leverage: Decimal,
    pub maintenance_margin_deduction: Decimal,
}

#[derive(Debug)]
pub(crate) struct MarketInput {
    pub spec: Observed<InstrumentSpec>,
    pub ticker: Observed<Ticker>,
    pub tiers: Observed<Vec<RiskTier>>,
    pub checked_at_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct MarketSnapshot {
    pub spec: InstrumentSpec,
    pub ticker: Ticker,
    pub tiers: Vec<RiskTier>,
    pub spec_stamp: Stamp,
    pub ticker_stamp: Stamp,
    pub tiers_stamp: Stamp,
    pub checked_at_ms: u64,
}
