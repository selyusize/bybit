mod gate;
#[allow(clippy::module_inception)]
mod limits;
mod model;
mod reduction;
mod valuation;

pub use gate::{
    EntryDecision, EntryDenial, EntryIntent, OpeningFinalization, PositionGateEvent,
    PositionGatePhase, PositionGateState,
};
pub(crate) use gate::{advance_gate, entry_denial, make_intent, reconcile_opening};
pub use reduction::{
    ReductionAssessment, ReductionChannel, ReductionDecision, ReductionDenial,
    ReductionFinalization, ReductionIntent, ReductionMargin, ReductionMark, ReductionReason,
    ReductionState,
};
pub(crate) use reduction::{
    advance_reduction, advance_reduction_finalization, build_assessment, reconcile_reduction,
    verified_open,
};
pub use valuation::ExitValuationMarket;
pub(crate) use valuation::derive;

pub(crate) use limits::{LimitBook, Prepared};
pub use model::{
    ExitValuationEvidence, LedgerValuationEvidence, LimitEntry, LimitHalt, LimitObservation,
    LimitOutcome, LimitPin, LimitRow, LimitSpec, LimitState, LimitTechnical, LimitValuation,
    PeriodLimit,
};
