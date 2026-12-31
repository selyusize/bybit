use crate::simulation::entity::{
    candle_history::{CandleInterval, HistoryReport},
    funding_history::{FundingEstimate, FundingHistory},
    trading_terms::TradingTerms,
};
use rust_decimal::Decimal;
use serde::Serialize;

pub struct Command<'a> {
    pub start_ms: u64,
    pub end_ms: u64,
    pub as_of_ms: u64,
    pub interval: CandleInterval,
    pub candles: Option<&'a HistoryReport>,
    pub funding: Option<&'a FundingHistory>,
    pub terms: &'a TradingTerms,
    pub estimates: &'a [FundingEstimate],
}

#[derive(Debug, Serialize)]
pub struct MarkBounds {
    pub settlement_ms: u64,
    pub lower: Decimal,
    pub upper: Decimal,
    pub receipts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TermGap {
    pub kind: &'static str,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct DailyAssessment {
    pub day_start_ms: u64,
    pub day_end_exclusive_ms: u64,
    pub missing_contract_bars: Vec<u64>,
    pub missing_mark_bars: Vec<u64>,
    pub fee_missing_ms: u64,
    pub tier_missing_ms: u64,
    pub interval_missing_ms: u64,
    pub late_terms_ms: u64,
    pub term_gaps: Vec<TermGap>,
    pub fee_revisions: Vec<u64>,
    pub tier_revisions: Vec<u64>,
    pub interval_revisions: Vec<u64>,
    pub funding_coverage_missing: bool,
    pub missing_settlements: Vec<u64>,
    pub unexpected_settlements: Vec<u64>,
    pub settled_seen: usize,
    pub estimates_seen: usize,
    pub mark_bounds: Vec<MarkBounds>,
    pub missing_settlement_mark: Vec<u64>,
    pub screening_ready: bool,
    pub terms_point_in_time_ready: bool,
    pub execution_ready: bool,
}

#[derive(Debug, Serialize)]
pub struct HistoryAssessment {
    pub version: u8,
    pub symbol: String,
    pub interval: CandleInterval,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub as_of_ms: u64,
    pub days: Vec<DailyAssessment>,
}
