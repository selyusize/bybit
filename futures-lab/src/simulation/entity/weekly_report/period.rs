use rust_decimal::Decimal;
use serde::Serialize;

pub(super) const TARGET: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct EquityRange {
    pub minimum: Decimal,
    pub maximum: Decimal,
}

impl EquityRange {
    pub(super) fn point(value: Decimal) -> Self {
        Self {
            minimum: value,
            maximum: value,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PeriodKind {
    Full,
    Partial,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WeekStatus {
    AtOrAboveTarget,
    BelowTarget,
    Negative,
    Unknown,
    Partial,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WeekLane {
    pub return_fraction: Option<EquityRange>,
    pub status: WeekStatus,
}

impl WeekLane {
    pub(super) fn from_fraction(period: PeriodKind, fraction: Option<EquityRange>) -> Self {
        let status = if period == PeriodKind::Partial {
            WeekStatus::Partial
        } else {
            match fraction {
                Some(r) if r.minimum >= TARGET => WeekStatus::AtOrAboveTarget,
                Some(r) if r.maximum < Decimal::ZERO => WeekStatus::Negative,
                Some(r) if r.minimum >= Decimal::ZERO && r.maximum < TARGET => {
                    WeekStatus::BelowTarget
                }
                _ => WeekStatus::Unknown,
            }
        };
        Self {
            return_fraction: fraction,
            status,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    NotMetInScenario,
    MetInScenario,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct WeekCounts {
    pub full_weeks: u64,
    pub at_or_above_target: u64,
    pub below_target: u64,
    pub negative: u64,
    pub unknown: u64,
    pub partial: u64,
    pub before_start_full_weeks: u64,
    pub target_status: TargetStatus,
}

impl WeekCounts {
    pub(super) fn from_weeks<'a>(weeks: impl Iterator<Item = &'a WeekLane>, before: u64) -> Self {
        let mut result = Self {
            full_weeks: 0,
            at_or_above_target: 0,
            below_target: 0,
            negative: 0,
            unknown: 0,
            partial: 0,
            before_start_full_weeks: before,
            target_status: TargetStatus::Unknown,
        };
        let mut failed = false;
        for week in weeks {
            match week.status {
                WeekStatus::Partial => {
                    result.partial += 1;
                    continue;
                }
                WeekStatus::AtOrAboveTarget => result.at_or_above_target += 1,
                WeekStatus::BelowTarget => result.below_target += 1,
                WeekStatus::Negative => result.negative += 1,
                WeekStatus::Unknown => result.unknown += 1,
            }
            result.full_weeks += 1;
            failed |= week.return_fraction.is_some_and(|r| r.maximum < TARGET);
        }
        result.target_status = if failed {
            TargetStatus::NotMetInScenario
        } else if result.full_weeks > 0 && result.full_weeks == result.at_or_above_target {
            TargetStatus::MetInScenario
        } else {
            TargetStatus::Unknown
        };
        result
    }
}
