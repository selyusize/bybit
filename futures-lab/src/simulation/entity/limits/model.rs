use crate::simulation::entity::ledger::{LedgerPin, LedgerSpec};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitSpec {
    pub ledger: LedgerSpec,
    pub start_ms: u64,
    pub week_anchor_ms: u64,
    pub max_valuation_age_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitValuation {
    pub equity: Decimal,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub receipt: String,
    pub ledger_pin: LedgerPin,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitObservation {
    pub id: String,
    pub decision_ms: u64,
    pub valuation: Option<LimitValuation>,
    pub reconciled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitHalt {
    Drawdown,
    CapitalExhausted,
    ObservationConflict,
    LedgerConflict,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitTechnical {
    AwaitingReconciliation,
    MissingValuation,
    InvalidValuation,
    StaleValuation,
    LedgerRegression,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodLimit {
    pub start_ms: u64,
    pub baseline: Option<Decimal>,
    pub baseline_effective_ms: Option<u64>,
    pub baseline_receipt: Option<String>,
    pub partial_run_start: bool,
    pub loss_latched: bool,
    pub awaiting_reconciliation: bool,
}

impl PeriodLimit {
    pub fn locked(&self) -> bool {
        self.loss_latched || self.awaiting_reconciliation || self.baseline.is_none()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitState {
    pub high_water: Decimal,
    pub current_equity: Option<Decimal>,
    pub day: PeriodLimit,
    pub week: PeriodLimit,
    pub halt_reasons: Vec<LimitHalt>,
    pub technical: Option<LimitTechnical>,
    pub unknown_valuation_seen: bool,
    pub last_decision_ms: Option<u64>,
    pub last_valuation: Option<LimitValuation>,
    pub last_ledger_pin: LedgerPin,
}

impl LimitState {
    pub fn financial_ready(&self) -> bool {
        self.current_equity
            .is_some_and(|equity| equity > Decimal::ZERO)
            && !self.day.locked()
            && !self.week.locked()
            && self.halt_reasons.is_empty()
            && self.technical.is_none()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitRow {
    pub version: u8,
    pub ordinal: u64,
    pub observation: LimitObservation,
    pub conflict: bool,
    pub state: LimitState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitEntry {
    pub row: LimitRow,
    pub chain_sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitPin {
    pub rows: u64,
    pub journal_sha256: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitOutcome {
    Applied { ordinal: u64 },
    Duplicate { ordinal: u64 },
    Conflict { ordinal: u64 },
}
