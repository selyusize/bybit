use crate::simulation::entity::candle_history::CandleInterval;

#[derive(Clone, Copy, Debug)]
pub struct Command<'a> {
    pub symbol: &'a str,
    pub interval: CandleInterval,
    pub start_ms: u64,
    pub end_ms: u64,
    pub page_size: u16,
}
