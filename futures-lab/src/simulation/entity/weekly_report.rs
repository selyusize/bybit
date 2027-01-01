mod financial;
#[allow(clippy::module_inception)]
mod weekly_report;
pub(crate) use financial::verify_outcome;
pub use financial::{EquityComponents, SampledDrawdown};

pub use weekly_report::{
    EquityPoint, EquityRange, EquitySource, LaneEquity, PeriodKind, ScreenWeeklyReport,
    TargetStatus, WeekLane, WeekStatus, WeeklyRow, WeeklySummary,
};
pub(crate) use weekly_report::{Observation, ReportState};
