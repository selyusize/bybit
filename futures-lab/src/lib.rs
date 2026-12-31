mod bootstrap;
mod cli;
mod infrastructure;
mod simulation;

pub use bootstrap::run;
pub use simulation::{command::calculate_goal::Report, error::Error};
