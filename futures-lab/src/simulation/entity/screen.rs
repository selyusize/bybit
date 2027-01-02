#[allow(clippy::module_inception)]
mod screen;

pub(crate) use screen::evaluate;
pub use screen::{
    ScreenBarEvidence, ScreenBarReport, ScreenBarRequest, ScreenCash, ScreenCosts,
    ScreenLiquidation, ScreenOpenPosition, ScreenPath, ScreenPathOrder, ScreenRange, ScreenStatus,
    ScreenTrigger, ScreenTriggerReason, ScreenUnknown, ScreenUnpriced,
};

mod candidate;

pub(crate) use candidate::CandidateState;
pub use candidate::{
    ScreenCandidateInput, ScreenCandidatePlan, ScreenCandidateReport, ScreenCandidateSkip,
    ScreenLatency,
};

mod entry;

pub(crate) use entry::EntryState;
pub use entry::{
    ScreenConditionalEntry, ScreenEntryAttempt, ScreenEntryInput, ScreenEntryOutcome,
    ScreenEntryPriceModel, ScreenEntryPricePoint, ScreenEntryReason, ScreenEntryReport,
    ScreenEntryScenario,
};

mod archive;

pub(crate) use archive::{ArchiveEntryState, ArchiveState};
pub use archive::{
    ScreenArchiveClock, ScreenArchiveEntryReport, ScreenArchiveFundingClock, ScreenArchiveHeader,
    ScreenArchiveInput, ScreenArchiveMinuteClock, ScreenArchiveReport, ScreenArchiveRequest,
    ScreenArchiveSource, ScreenArchiveUnknown,
};

mod size;

pub(crate) use size::evaluate as evaluate_size;
pub use size::{
    ScreenSizingCandidate, ScreenSizingCapital, ScreenSizingDisposition, ScreenSizingFunding,
    ScreenSizingLot, ScreenSizingMarginProxy, ScreenSizingPrices, ScreenSizingReason,
    ScreenSizingReport, ScreenSizingRequest, ScreenSizingSpecProof, ScreenSizingUnknown,
    ScreenTermProof,
};

mod position;

pub(crate) use position::ArchivePositionState;
pub use position::{
    ScreenArchiveAccountScenario, ScreenArchivePositionInput, ScreenArchivePositionObservation,
    ScreenArchivePositionResolution,
};

mod mark;

pub use mark::{
    ScreenArchiveMarkGap, ScreenArchiveMarkGapReason, ScreenArchiveMarkReport,
    ScreenArchiveMarkVariant, ScreenArchiveMarkVariantStatus,
};

mod funding;

pub use funding::{
    ScreenArchiveFundingCashRange, ScreenArchiveFundingExposure, ScreenArchiveFundingMarkBar,
    ScreenArchiveFundingReport, ScreenArchiveFundingVariant, ScreenArchiveUnexpectedFunding,
};

mod exit;

pub use exit::{
    ScreenArchiveChannelEvidence, ScreenArchiveExitAction, ScreenArchiveExitPriceModel,
    ScreenArchiveExitReason, ScreenArchiveExitReport, ScreenArchiveExitScenario,
    ScreenArchiveExitStatus, ScreenArchiveExitUnpriced, ScreenArchiveExitVariant,
    ScreenArchiveTriggerWindow,
};

mod finance;

pub use finance::{
    ScreenArchiveFinanceUnknown, ScreenArchiveFinancialLimit, ScreenArchiveFinancialLimitStatus,
    ScreenArchiveFinancialMode, ScreenArchiveFinancialReport, ScreenArchiveFinancialScenario,
    ScreenArchiveFinancialValuation, ScreenArchiveFinancialVariant, ScreenArchiveMoneyRange,
};

mod outcome;

pub use outcome::{ScreenArchiveOutcomeLane, ScreenArchiveOutcomePath, ScreenArchiveOutcomeReport};

mod warmup;

pub(crate) use warmup::warmup;
pub use warmup::{FoldWarmup, FoldWarmupBar, FoldWarmupEvidence, FoldWarmupRequest};

mod selection;

pub(crate) use selection::FoldCandidateState;
pub use selection::{FoldCandidateHeader, FoldCandidateObservation};

mod opening;

pub(crate) use opening::FoldOpeningState;
pub use opening::{
    FoldOpeningObservation, FoldOpeningPhase, FoldOpeningResolution, FoldOpeningScenario,
};

mod reduction;

pub use reduction::{
    FoldReductionIntent, FoldReductionReport, FoldReductionScenario, FoldReductionStatus,
    FoldReductionUnknown, FoldReductionVariant,
};

mod reduction_price;

pub use reduction_price::{
    FoldReductionFill, FoldReductionOutcome, FoldReductionPricingScenario, FoldReductionReference,
    FoldReductionResolution, FoldReductionResolutionUnknown,
};

mod fold_funding;

pub use fold_funding::{
    FoldFundingBatch, FoldFundingExposure, FoldFundingSettlement, FoldUnexpectedFunding,
};
