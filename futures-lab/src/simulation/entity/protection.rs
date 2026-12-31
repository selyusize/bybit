#[allow(clippy::module_inception)]
mod protection;

pub use protection::{
    ExitReason, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
    ProtectionPhase, ProtectionReport, ProtectionSkip, Reconciliation, ReconciliationKind,
};
pub(crate) use protection::{ProtectionState, stop_level};
