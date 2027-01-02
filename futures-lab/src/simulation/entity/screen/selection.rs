use super::{
    ArchiveState, FoldWarmup, FoldWarmupRequest, ScreenArchiveFundingClock, ScreenArchiveHeader,
    ScreenArchiveInput, ScreenArchiveReport, ScreenArchiveRequest, ScreenCosts,
    ScreenEntryScenario, warmup,
};
use crate::{
    Error,
    simulation::entity::{
        dataset::VerifiedDataset,
        trend::TrendExposure,
        validation::{FoldEntryDecision, FoldEntryTiming, FoldWindow, SelectionFold},
    },
};
use serde::Serialize;

const HOUR_MS: u64 = 3_600_000;

#[derive(Debug, Serialize)]
pub struct FoldCandidateHeader {
    pub model_version: &'static str,
    pub window: FoldWindow,
    pub current: ScreenArchiveHeader,
    pub warmup: Option<FoldWarmup>,
    pub initial_exposure: TrendExposure,
    pub all_eligible_hours_assume_flat: bool,
    pub candidate_only: bool,
    pub confirmation_eligible: bool,
}

#[derive(Debug, Serialize)]
pub struct FoldCandidateObservation {
    pub expected_start_ms: u64,
    pub expected_end_ms: u64,
    pub planned_decision_at_ms: u64,
    pub timing: FoldEntryDecision,
    pub archive: Option<ScreenArchiveReport>,
    pub confirmation_eligible: bool,
}

impl FoldCandidateObservation {
    pub(super) fn isolated(mut self) -> Self {
        if let Some(row) = &mut self.archive {
            row.model_version = "F1-fold-candidate-source-v1";
            row.row.model_version = "F1-fold-candidate-assumed-v1";
            if let Some(trend) = &mut row.row.trend {
                trend.model_version = "F1-001-trend-fold-assumed-v1";
            }
        }
        self
    }
}

pub(crate) struct FoldCandidateState<'a> {
    fold: SelectionFold,
    header: FoldCandidateHeader,
    archive: ArchiveState<'a>,
    next_start_ms: u64,
}

impl<'a> FoldCandidateState<'a> {
    pub(crate) fn new(
        fold: &SelectionFold,
        current: &'a VerifiedDataset,
        previous: Option<(&VerifiedDataset, u16)>,
        request: ScreenArchiveRequest,
    ) -> Result<Self, Error> {
        fold.require_dataset(current.reference())?;
        let window = fold.window();
        if request.start_ms != window.start_ms
            || request.end_exclusive_ms != window.end_exclusive_ms
        {
            return Err(Error::ValidationFoldMismatch);
        }
        let mut archive = ArchiveState::new(current, request)?;
        let prior = if let Some((dataset, hours)) = previous {
            let r = &archive.header().request;
            let evidence = warmup(
                fold,
                dataset,
                &FoldWarmupRequest {
                    symbol: r.symbol.clone(),
                    hours,
                    clock: r.clock.clone(),
                    run_as_of_ms: r.run_as_of_ms,
                },
            )?;
            archive.seed_warmup(&evidence)?;
            Some(evidence)
        } else {
            None
        };
        let mut pinned = archive.header().clone();
        pinned.model_version = "F1-fold-candidate-source-v1";
        Ok(Self {
            fold: SelectionFold::new(window.partition)?,
            header: FoldCandidateHeader {
                model_version: "F1-fold-candidates-v1",
                window,
                current: pinned,
                warmup: prior,
                initial_exposure: TrendExposure::Flat,
                all_eligible_hours_assume_flat: true,
                candidate_only: true,
                confirmation_eligible: false,
            },
            archive,
            next_start_ms: window.start_ms,
        })
    }

    pub(crate) fn header(&self) -> &FoldCandidateHeader {
        &self.header
    }

    pub(super) fn register_entry_scenario(&mut self, scenario: ScreenEntryScenario) {
        self.archive.register_entry_scenario(scenario.clone());
        self.header.current.entry_scenario = Some(scenario);
        self.header.model_version = "F1-fold-opening-source-v1";
        self.header.all_eligible_hours_assume_flat = false;
    }

    pub(super) fn register_funding_clock(
        &mut self,
        current: &'a VerifiedDataset,
        clock: ScreenArchiveFundingClock,
    ) -> Result<(), Error> {
        self.archive
            .register_funding_clock(current, clock.clone())?;
        self.header.current.funding_clock = Some(clock);
        Ok(())
    }

    pub(super) fn archive(&self) -> &ArchiveState<'a> {
        &self.archive
    }

    pub(super) fn archive_header(&self) -> &ScreenArchiveHeader {
        self.archive.header()
    }

    pub(crate) fn observe(
        &mut self,
        start: u64,
        costs: Option<&ScreenCosts>,
    ) -> Result<FoldCandidateObservation, Error> {
        self.observe_internal(start, costs, TrendExposure::Flat)
            .map(FoldCandidateObservation::isolated)
    }

    pub(super) fn observe_internal(
        &mut self,
        start: u64,
        costs: Option<&ScreenCosts>,
        exposure: TrendExposure,
    ) -> Result<FoldCandidateObservation, Error> {
        if start != self.next_start_ms || start >= self.header.window.end_exclusive_ms {
            return Err(Error::InvalidValidationTiming);
        }
        let end = start.checked_add(HOUR_MS).ok_or(Error::Arithmetic)?;
        let decision = end
            .checked_add(self.header.current.request.clock.decision_delay_ms)
            .ok_or(Error::Arithmetic)?;
        let timing = self.fold.assess_entry(FoldEntryTiming {
            signal_close_ms: end,
            decision_at_ms: decision,
        })?;
        let archive = if timing == FoldEntryDecision::OutsideFold {
            None
        } else {
            let exposure = if timing == FoldEntryDecision::EligibleTimingOnly {
                exposure
            } else {
                TrendExposure::Unknown
            };
            let row = self.archive.observe(ScreenArchiveInput {
                expected_start_ms: start,
                costs,
                exposure,
            })?;
            if exposure != TrendExposure::Flat
                && (row.row.candidate.is_some()
                    || row
                        .row
                        .trend
                        .as_ref()
                        .is_some_and(|t| t.candidate.is_some()))
            {
                return Err(Error::InvalidScreen);
            }
            Some(row)
        };
        self.next_start_ms = end;
        Ok(FoldCandidateObservation {
            expected_start_ms: start,
            expected_end_ms: end,
            planned_decision_at_ms: decision,
            timing,
            archive,
            confirmation_eligible: false,
        })
    }
}
