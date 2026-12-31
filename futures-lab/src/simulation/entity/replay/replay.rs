use crate::simulation::entity::dataset::{
    DatasetAvailability, DatasetClass, DatasetCoverage, DatasetPartition, DatasetRecord, DatasetRef,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayTie {
    SingleSourceSequence,
    CrossSourceUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayDecision {
    ObserveOnly,
    AmbiguousOrderNoAction,
    NotYetEffectiveNoAction,
    LateObservationNoRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayRow {
    pub version: u8,
    pub ordinal: u64,
    pub decision_at_ms: u64,
    pub partition: DatasetPartition,
    pub data_class: DatasetClass,
    pub availability_model: DatasetAvailability,
    pub coverage: DatasetCoverage,
    pub tie: ReplayTie,
    pub late_effective: bool,
    pub decision: ReplayDecision,
    pub record: DatasetRecord,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayEntry {
    pub row: ReplayRow,
    pub chain_sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayCheckpoint {
    pub version: u8,
    pub reference: DatasetRef,
    pub as_of_ms: u64,
    pub consumed: u64,
    pub journal_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct ReplayReport {
    pub entries: Vec<ReplayEntry>,
    pub checkpoint: ReplayCheckpoint,
    pub data_class: DatasetClass,
    pub availability_model: DatasetAvailability,
    pub coverage: DatasetCoverage,
    pub execution_ready: bool,
}
