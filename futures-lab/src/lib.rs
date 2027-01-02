mod bootstrap;
mod cli;
mod infrastructure;
mod simulation;

pub use bootstrap::run;
pub use simulation::{command::calculate_goal::Report, error::Error};

pub use bootstrap::read_market;
pub use simulation::entity::market_snapshot::{
    InstrumentSpec, MarketSnapshot, RiskTier, Stamp, Ticker,
};

pub use bootstrap::{CliReport, run_cli};
pub use simulation::command::calculate_sizing::SizingReport;

pub use bootstrap::read_history;
pub use simulation::command::read_history::Command as HistoryRequest;
pub use simulation::entity::candle_history::{
    Candle, CandleInterval, CandleKind, CandleValues, HistoryReport, PageEvidence,
};

pub use bootstrap::{assess_history, read_funding_history};
pub use simulation::command::assess_history::{
    Command as AssessmentRequest, DailyAssessment, HistoryAssessment, MarkBounds, TermGap,
};
pub use simulation::command::read_funding_history::Command as FundingRequest;
pub use simulation::entity::funding_history::{
    FundingEstimate, FundingHistory, FundingPageEvidence, SettledFunding,
};
pub use simulation::entity::trading_terms::{
    EvidenceKind, FeeRates, FundingInterval, RiskSchedule, TermVersion, TradingTerms,
};

pub use bootstrap::{read_dataset, seal_dataset, verify_dataset};
pub use simulation::entity::dataset::{
    DatasetAvailability, DatasetClass, DatasetCoverage, DatasetManifest, DatasetPartition,
    DatasetRange, DatasetRecord, DatasetRecordKind, DatasetRef, DatasetSource, DatasetSpec,
    SegmentManifest, VerifiedDataset,
};

pub use bootstrap::replay_dataset;
pub use simulation::entity::replay::{
    ReplayCheckpoint, ReplayDecision, ReplayEntry, ReplayReport, ReplayRow, ReplayTie,
};

pub use bootstrap::{LedgerSession, create_ledger, open_ledger};
pub use simulation::entity::ledger::{
    FundingAllocation, FundingAlternative, FundingMark, LedgerEntry, LedgerEvent, LedgerMark,
    LedgerOutcome, LedgerPin, LedgerRow, LedgerSpec, LedgerView, PositionSide,
};

pub use bootstrap::assess_margin;
pub use simulation::entity::margin::{
    LiquidationBoundary, MarginMode, MarginReport, MarginRequest, MarginStatus,
};

pub use bootstrap::{TrendSession, create_trend};
pub use simulation::entity::trend::{
    TrendDirection, TrendDisposition, TrendExposure, TrendInput, TrendRegime, TrendReport,
    TrendVolatility,
};

pub use bootstrap::{ProtectionSession, create_protection};
pub use simulation::entity::protection::{
    ExitReason, FrozenCandidate, PriceEvidence, ProtectionAction, ProtectionEvent,
    ProtectionObservation, ProtectionPhase, ProtectionReport, ProtectionSkip, Reconciliation,
    ReconciliationKind,
};

pub use bootstrap::assess_lot_cost;
pub use simulation::entity::lot_cost::{
    BookEvidence, BookLevel, CostProfile, CostReason, FundingBasis, FundingBasisKind,
    LotCostReport, LotCostRequest,
};

pub use bootstrap::assess_f1_size;
pub use simulation::entity::f1_size::{
    F1SizingReport, F1SizingRequest, GridCandidate, GridDisposition, GridReason,
};

pub use bootstrap::{LimitSession, create_limits, open_limits};
pub use simulation::entity::limits::{
    EntryDecision, EntryDenial, EntryIntent, ExitValuationEvidence, ExitValuationMarket,
    LedgerValuationEvidence, LimitEntry, LimitHalt, LimitObservation, LimitOutcome, LimitPin,
    LimitRow, LimitSpec, LimitState, LimitTechnical, LimitValuation, OpeningFinalization,
    PeriodLimit, PositionGateEvent, PositionGatePhase, PositionGateState, ReductionAssessment,
    ReductionChannel, ReductionDecision, ReductionDenial, ReductionFinalization, ReductionIntent,
    ReductionMargin, ReductionMark, ReductionReason, ReductionState,
};

pub use bootstrap::assess_screen_bar;
pub use simulation::entity::screen::{
    ScreenBarEvidence, ScreenBarReport, ScreenBarRequest, ScreenCash, ScreenCosts,
    ScreenLiquidation, ScreenOpenPosition, ScreenPath, ScreenPathOrder, ScreenRange, ScreenStatus,
    ScreenTrigger, ScreenTriggerReason, ScreenUnknown, ScreenUnpriced,
};

pub use bootstrap::{ScreenCandidateSession, create_screen_candidates};
pub use simulation::entity::screen::{
    ScreenCandidateInput, ScreenCandidatePlan, ScreenCandidateReport, ScreenCandidateSkip,
    ScreenLatency,
};

pub use bootstrap::{ScreenEntrySession, create_screen_entries};
pub use simulation::entity::screen::{
    ScreenConditionalEntry, ScreenEntryAttempt, ScreenEntryInput, ScreenEntryOutcome,
    ScreenEntryPriceModel, ScreenEntryPricePoint, ScreenEntryReason, ScreenEntryReport,
    ScreenEntryScenario,
};

pub use bootstrap::{
    ScreenArchiveEntrySession, ScreenArchiveSession, create_screen_archive_candidates,
    create_screen_archive_entries,
};
pub use simulation::entity::screen::{
    ScreenArchiveClock, ScreenArchiveEntryReport, ScreenArchiveHeader, ScreenArchiveInput,
    ScreenArchiveReport, ScreenArchiveRequest, ScreenArchiveSource, ScreenArchiveUnknown,
};

pub use bootstrap::assess_screen_size;
pub use simulation::entity::screen::{
    ScreenSizingCandidate, ScreenSizingCapital, ScreenSizingDisposition, ScreenSizingFunding,
    ScreenSizingLot, ScreenSizingMarginProxy, ScreenSizingPrices, ScreenSizingReason,
    ScreenSizingReport, ScreenSizingRequest, ScreenSizingSpecProof, ScreenSizingUnknown,
    ScreenTermProof,
};

pub use bootstrap::{
    ScreenArchivePositionSession, create_screen_archive_minute_positions,
    create_screen_archive_positions,
};
pub use simulation::entity::screen::ScreenArchiveMinuteClock;
pub use simulation::entity::screen::{
    ScreenArchiveAccountScenario, ScreenArchivePositionInput, ScreenArchivePositionObservation,
    ScreenArchivePositionResolution,
};

pub use simulation::entity::screen::{
    ScreenArchiveMarkGap, ScreenArchiveMarkGapReason, ScreenArchiveMarkReport,
    ScreenArchiveMarkVariant, ScreenArchiveMarkVariantStatus,
};

pub use bootstrap::create_screen_archive_funding_positions;
pub use simulation::entity::screen::{
    ScreenArchiveFundingCashRange, ScreenArchiveFundingClock, ScreenArchiveFundingExposure,
    ScreenArchiveFundingMarkBar, ScreenArchiveFundingReport, ScreenArchiveFundingVariant,
    ScreenArchiveUnexpectedFunding,
};

pub use bootstrap::create_screen_archive_exit_positions;
pub use simulation::entity::screen::{
    ScreenArchiveChannelEvidence, ScreenArchiveExitAction, ScreenArchiveExitPriceModel,
    ScreenArchiveExitReason, ScreenArchiveExitReport, ScreenArchiveExitScenario,
    ScreenArchiveExitStatus, ScreenArchiveExitUnpriced, ScreenArchiveExitVariant,
    ScreenArchiveTriggerWindow,
};

pub use bootstrap::create_screen_archive_financial_positions;
pub use simulation::entity::screen::{
    ScreenArchiveFinanceUnknown, ScreenArchiveFinancialLimit, ScreenArchiveFinancialLimitStatus,
    ScreenArchiveFinancialMode, ScreenArchiveFinancialReport, ScreenArchiveFinancialScenario,
    ScreenArchiveFinancialValuation, ScreenArchiveFinancialVariant, ScreenArchiveMoneyRange,
};

pub use simulation::entity::screen::{
    ScreenArchiveOutcomeLane, ScreenArchiveOutcomePath, ScreenArchiveOutcomeReport,
};

pub use simulation::entity::screen_run::{ScreenJournalSeal, ScreenRunSummary, ScreenSealKind};

pub use simulation::entity::weekly_report::{
    EquityComponents, EquityPoint, EquityRange, EquitySource, ExpenseCurrency, ExpenseProjection,
    ExternalExpense, ExternalExpenseSchedule, FxQuote, FxSale, FxScenario, LaneEquity, PeriodKind,
    RubExhaustion, RubInitialOutlay, RubLaneValue, RubPoint, RubScenarioReport, RubWeek,
    RubWeekLane, RubWeeklySummary, SampledDrawdown, ScreenWeeklyReport, TargetStatus,
    WeekCountRange, WeekCounts, WeekLane, WeekStatus, WeeklyRow, WeeklyStatistics, WeeklySummary,
};

pub use bootstrap::read_selection_fold;
pub use simulation::entity::validation::{
    FoldEntryDecision, FoldEntryTiming, FoldExitTiming, FoldOutcomeDecision, FoldOutcomeTiming,
    FoldTimestamp, FoldWindow, SelectionFold,
};

pub use bootstrap::read_selection_warmup;
pub use simulation::entity::screen::{
    FoldWarmup, FoldWarmupBar, FoldWarmupEvidence, FoldWarmupRequest,
};

pub use bootstrap::{FoldCandidateSession, create_selection_candidates};
pub use simulation::entity::screen::{FoldCandidateHeader, FoldCandidateObservation};

pub use bootstrap::{FoldOpeningSession, create_selection_opening};
pub use simulation::entity::screen::{
    FoldOpeningObservation, FoldOpeningPhase, FoldOpeningResolution, FoldOpeningScenario,
};

pub use simulation::entity::screen::{
    FoldReductionIntent, FoldReductionReport, FoldReductionScenario, FoldReductionStatus,
    FoldReductionUnknown, FoldReductionVariant,
};

pub use simulation::entity::screen::{
    FoldReductionFill, FoldReductionOutcome, FoldReductionPricingScenario, FoldReductionReference,
    FoldReductionResolution, FoldReductionResolutionUnknown,
};

pub use simulation::entity::screen::{
    FoldFundingBatch, FoldFundingExposure, FoldFundingSettlement, FoldUnexpectedFunding,
};
