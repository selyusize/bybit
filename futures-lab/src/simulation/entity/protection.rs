#[allow(clippy::module_inception)]
mod protection;

pub use protection::{
    ExitReason, FrozenCandidate, PriceEvidence, ProtectionAction, ProtectionEvent,
    ProtectionObservation, ProtectionPhase, ProtectionReport, ProtectionSkip, Reconciliation,
    ReconciliationKind,
};
pub(crate) use protection::{HOLD_MS, ProtectionState, channel_crossed, stop_crossed, stop_level};
