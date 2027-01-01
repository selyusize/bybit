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
