use crate::simulation::entity::{
    dataset::DatasetRef,
    market_snapshot::InstrumentSpec,
    screen::{
        ScreenArchiveAccountScenario, ScreenArchiveFinancialMode, ScreenArchiveHeader,
        ScreenArchivePositionObservation, ScreenArchivePositionResolution, ScreenArchiveRequest,
        ScreenCosts, ScreenEntryScenario,
    },
    trading_terms::{FeeRates, FundingInterval, RiskSchedule, TermVersion},
};
use serde::{Deserialize, Serialize};

pub(crate) const FORMAT: &str = "screen_ndjson_v1";
pub(crate) const HOUR_MS: u64 = 3_600_000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scenario {
    pub dataset: DatasetRef,
    pub request: ScreenArchiveRequest,
    pub entry_scenario: ScreenEntryScenario,
    pub account: ScreenArchiveAccountScenario,
    pub mode: ScreenArchiveFinancialMode,
    pub costs: Option<ScreenCosts>,
    pub spec: Option<TermVersion<InstrumentSpec>>,
    pub fees: Vec<TermVersion<FeeRates>>,
    pub tiers: Vec<TermVersion<RiskSchedule>>,
    pub intervals: Vec<TermVersion<FundingInterval>>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Row<'a> {
    Header {
        format: &'static str,
        archive: &'a ScreenArchiveHeader,
        scenario: &'a Scenario,
    },
    Observation {
        report: &'a ScreenArchivePositionObservation,
    },
    Resolution {
        report: &'a ScreenArchivePositionResolution,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenRunSummary {
    pub observations: u64,
    pub resolutions: u64,
    pub conditional_openings: u64,
    pub entry_pending_at_end: bool,
    pub position_unresolved: bool,
    pub first_position_only: bool,
    pub screening_only: bool,
    pub risk_path_verified: bool,
    pub execution_verified: bool,
    pub confirmation_eligible: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSealKind {
    Seal,
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenJournalSeal {
    pub kind: ScreenSealKind,
    pub summary: ScreenRunSummary,
    pub prefix_sha256: String,
}
