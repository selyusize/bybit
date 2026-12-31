#[allow(clippy::module_inception)]
mod f1_size;

pub(crate) use f1_size::evaluate;
pub use f1_size::{F1SizingReport, F1SizingRequest, GridCandidate, GridDisposition, GridReason};
