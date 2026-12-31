use crate::simulation::entity::market_snapshot::{MarketSnapshot, Stamp};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct FundingEstimate {
    pub symbol: String,
    pub settlement_ms: u64,
    pub estimated_rate: Decimal,
    pub available_at_ms: u64,
    pub receipt: String,
}

impl FundingEstimate {
    pub fn from_snapshot(snapshot: &MarketSnapshot) -> Self {
        Self {
            symbol: snapshot.ticker.symbol.clone(),
            settlement_ms: snapshot.ticker.next_funding_time_ms,
            estimated_rate: snapshot.ticker.estimated_funding_rate,
            available_at_ms: snapshot.ticker_stamp.available_at_ms,
            receipt: snapshot.ticker_stamp.receipt.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettledFunding {
    pub settlement_ms: u64,
    pub settled_rate: Decimal,
    pub available_at_ms: u64,
    pub receipt: String,
}

#[derive(Debug)]
pub(crate) struct FundingRow {
    pub symbol: String,
    pub settlement_ms: u64,
    pub rate: Decimal,
}

#[derive(Debug, Serialize)]
pub struct FundingPageEvidence {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub limit: u16,
    pub rows: usize,
    pub saturated: bool,
    pub stamp: Stamp,
}

#[derive(Debug, Serialize)]
pub struct FundingHistory {
    pub version: u8,
    pub symbol: String,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub checked_at_ms: u64,
    pub availability_basis: &'static str,
    pub records: Vec<SettledFunding>,
    pub pages: Vec<FundingPageEvidence>,
}
