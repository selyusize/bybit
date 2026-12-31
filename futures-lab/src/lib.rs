mod bootstrap;
mod cli;
mod infrastructure;
mod simulation;

pub use bootstrap::run;
pub use simulation::{command::calculate_goal::Report, error::Error};

pub use bootstrap::read_market;
pub use simulation::entity::market_snapshot::{
    InstrumentSpec, MarketSnapshot, RiskTier, Stamp, Ticker,
};

pub use bootstrap::{CliReport, run_cli};
pub use simulation::command::calculate_sizing::SizingReport;

pub use bootstrap::read_history;
pub use simulation::command::read_history::Command as HistoryRequest;
pub use simulation::entity::candle_history::{
    Candle, CandleInterval, CandleKind, CandleValues, HistoryReport, PageEvidence,
};
