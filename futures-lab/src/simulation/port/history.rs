use crate::{
    Error,
    simulation::entity::{
        candle_history::{CandleInterval, CandleKind, PageBar},
        market_snapshot::Stamp,
    },
};

#[derive(Clone, Copy)]
pub(crate) struct PageRequest<'a> {
    pub symbol: &'a str,
    pub kind: CandleKind,
    pub interval: CandleInterval,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub limit: u16,
}

pub(crate) struct Page {
    pub category: String,
    pub symbol: String,
    pub stamp: Stamp,
    pub bars: Vec<PageBar>,
}

#[async_trait::async_trait]
pub(crate) trait Source {
    fn now_ms(&self) -> Result<u64, Error>;
    async fn page(&self, query: PageRequest<'_>) -> Result<Page, Error>;
}
