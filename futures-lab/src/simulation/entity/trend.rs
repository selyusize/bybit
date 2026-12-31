#[allow(clippy::module_inception)]
mod trend;

pub(crate) use trend::TrendState;
pub use trend::{
    TrendDirection, TrendDisposition, TrendExposure, TrendInput, TrendRegime, TrendReport,
    TrendVolatility,
};
