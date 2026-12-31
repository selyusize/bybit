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
