mod conversion;
pub(crate) use conversion::FxFile;
pub use conversion::{
    FxQuote, FxSale, FxScenario, RubInitialOutlay, RubLaneValue, RubPoint, RubScenarioReport,
    RubWeek, RubWeekLane, RubWeeklySummary,
};
mod expenses;
pub use expenses::{
    ExpenseCurrency, ExpenseProjection, ExternalExpense, ExternalExpenseSchedule, RubExhaustion,
};
mod financial;
mod period;
pub use period::{EquityRange, PeriodKind, TargetStatus, WeekCounts, WeekLane, WeekStatus};
mod statistics;
pub use statistics::{WeekCountRange, WeeklyStatistics};
#[allow(clippy::module_inception)]
mod weekly_report;
pub(crate) use financial::verify_outcome;
pub use financial::{EquityComponents, SampledDrawdown};

pub use weekly_report::{
    EquityPoint, EquitySource, LaneEquity, ScreenWeeklyReport, WeeklyRow, WeeklySummary,
};
pub(crate) use weekly_report::{Observation, ReportState};
