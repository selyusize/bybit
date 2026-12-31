#[allow(clippy::module_inception)]
mod candle_history;

pub(crate) use candle_history::PageBar;
pub use candle_history::{
    Candle, CandleInterval, CandleKind, CandleValues, HistoryReport, PageEvidence,
};
