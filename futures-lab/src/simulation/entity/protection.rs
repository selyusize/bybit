#[allow(clippy::module_inception)]
mod protection;

pub(crate) use protection::ProtectionState;
pub use protection::{
    ExitReason, PriceEvidence, ProtectionAction, ProtectionEvent, ProtectionObservation,
    ProtectionPhase, ProtectionReport, ProtectionSkip, Reconciliation, ReconciliationKind,
};
