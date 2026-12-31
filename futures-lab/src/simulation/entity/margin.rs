#[allow(clippy::module_inception)]
mod margin;
pub(crate) use margin::evaluate;
pub use margin::{LiquidationBoundary, MarginMode, MarginReport, MarginRequest, MarginStatus};
