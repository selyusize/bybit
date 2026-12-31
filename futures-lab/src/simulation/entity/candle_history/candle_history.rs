use crate::simulation::entity::market_snapshot::Stamp;
use rust_decimal::Decimal;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandleInterval {
    Minute,
    Hour,
}

impl CandleInterval {
    pub fn minutes(self) -> u16 {
        match self {
            Self::Minute => 1,
            Self::Hour => 60,
        }
    }

    pub fn milliseconds(self) -> u64 {
        u64::from(self.minutes()) * 60_000
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandleKind {
    Contract,
    Mark,
}

impl CandleKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contract => "contract",
            Self::Mark => "mark",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CandleValues {
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume_base: Option<Decimal>,
    pub turnover_quote: Option<Decimal>,
}

impl CandleValues {
    pub(crate) fn valid(&self, kind: CandleKind) -> bool {
        self.low > Decimal::ZERO
            && self.low <= self.open
            && self.low <= self.close
            && self.high >= self.open
            && self.high >= self.close
            && match kind {
                CandleKind::Contract => {
                    self.volume_base.is_some_and(|v| v >= Decimal::ZERO)
                        && self.turnover_quote.is_some_and(|v| v >= Decimal::ZERO)
                }
                CandleKind::Mark => self.volume_base.is_none() && self.turnover_quote.is_none(),
            }
    }
}

#[derive(Debug)]
pub(crate) struct PageBar {
    pub start_ms: u64,
    pub values: CandleValues,
}

#[derive(Debug, Serialize)]
pub struct Candle {
    pub start_ms: u64,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub values: CandleValues,
    pub receipt: String,
}

#[derive(Debug, Serialize)]
pub struct PageEvidence {
    pub kind: CandleKind,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub limit: u16,
    pub first_bar_ms: u64,
    pub last_bar_ms: u64,
    pub rows: usize,
    pub stamp: Stamp,
}

#[derive(Debug, Serialize)]
pub struct HistoryReport {
    pub version: u8,
    pub symbol: String,
    pub interval: CandleInterval,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub checked_at_ms: u64,
    pub availability_basis: &'static str,
    pub contract: Vec<Candle>,
    pub mark: Vec<Candle>,
    pub pages: Vec<PageEvidence>,
}
