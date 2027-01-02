#[allow(clippy::module_inception)]
mod protection;

pub(crate) use protection::{
    ENTRY_MS, HOLD_MS, ProtectionState, channel_crossed, stop_crossed, stop_level,
};
pub use protection::{
    ExitReason, FrozenCandidate, PriceEvidence, ProtectionAction, ProtectionEvent,
    ProtectionObservation, ProtectionPhase, ProtectionReport, ProtectionSkip, Reconciliation,
    ReconciliationKind,
};
