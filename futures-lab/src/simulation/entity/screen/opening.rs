use super::{
    FoldCandidateHeader, FoldCandidateObservation, ScreenArchiveAccountScenario,
    ScreenArchiveFundingClock, ScreenArchiveRequest, ScreenCosts, ScreenEntryInput,
    ScreenEntryOutcome, ScreenEntryPriceModel, ScreenEntryReport, ScreenEntryScenario,
    ScreenOpenPosition, ScreenSizingCandidate, ScreenSizingDisposition, ScreenSizingReport,
    ScreenSizingRequest,
    entry::EntryResolution,
    fold_funding::{FoldFundingBatch, FoldFundingState},
    position::{flat_capital, open_geometry},
    reduction::{FoldReductionReport, FoldReductionScenario, FoldReductionState},
    screen::receipt,
    selection::FoldCandidateState,
    size,
};
use crate::{
    Error,
    simulation::entity::{
        dataset::VerifiedDataset,
        market_snapshot::InstrumentSpec,
        trading_terms::{FeeRates, FundingInterval, RiskSchedule, TermVersion, TradingTerms},
        trend::TrendExposure,
        validation::{
            FoldEntryDecision, FoldEntryTiming, FoldOutcomeDecision, FoldOutcomeTiming,
            FoldTimestamp, SelectionFold,
        },
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoldOpeningScenario {
    pub entry: ScreenEntryScenario,
    pub account: ScreenArchiveAccountScenario,
    pub costs: Option<ScreenCosts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduction: Option<FoldReductionScenario>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub funding_clock: Option<ScreenArchiveFundingClock>,
    pub spec: Option<TermVersion<InstrumentSpec>>,
    pub fees: Vec<TermVersion<FeeRates>>,
    pub tiers: Vec<TermVersion<RiskSchedule>>,
    pub intervals: Vec<TermVersion<FundingInterval>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldOpeningPhase {
    Flat,
    Pending,
    OpenUnresolved,
    ReductionUnresolved,
}

#[derive(Debug, Serialize)]
pub struct FoldOpeningObservation {
    pub model_version: &'static str,
    pub candidate: FoldCandidateObservation,
    pub sizing: Option<ScreenSizingReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduction: Option<FoldReductionReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub funding: Option<FoldFundingBatch>,
    pub phase: FoldOpeningPhase,
    pub confirmation_eligible: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FoldOpeningResolution {
    pub model_version: &'static str,
    pub entry: ScreenEntryReport,
    pub sizing: ScreenSizingReport,
    pub position: Option<ScreenOpenPosition>,
    pub outcome_timing: Option<FoldOutcomeDecision>,
    pub phase: FoldOpeningPhase,
    pub confirmation_eligible: bool,
}

enum OpeningState {
    Flat,
    Pending(Box<ScreenSizingReport>),
    Open(Box<FoldOpeningResolution>),
}

pub(crate) struct FoldOpeningState<'a> {
    market: FoldCandidateState<'a>,
    fold: SelectionFold,
    scenario: FoldOpeningScenario,
    terms: TradingTerms,
    resolution: EntryResolution,
    reduction: Option<FoldReductionState>,
    funding: Option<FoldFundingState>,
    phase: OpeningState,
}

impl<'a> FoldOpeningState<'a> {
    pub(crate) fn new(
        fold: &SelectionFold,
        current: &'a VerifiedDataset,
        previous: Option<(&VerifiedDataset, u16)>,
        request: ScreenArchiveRequest,
        scenario: FoldOpeningScenario,
    ) -> Result<Self, Error> {
        if scenario.entry.price_model != ScreenEntryPriceModel::ReferenceProxy
            || !receipt(&scenario.account.source_ref)
            || scenario.account.registered_at_ms == 0
            || scenario.account.registered_at_ms > request.run_as_of_ms
            || scenario.account.initial_balance <= Decimal::ZERO
        {
            return Err(Error::InvalidScreen);
        }
        let resolution = EntryResolution::new(scenario.entry.clone(), request.run_as_of_ms)?;
        let reduction = scenario
            .reduction
            .clone()
            .map(|registered| FoldReductionState::new(registered, request.run_as_of_ms))
            .transpose()?;
        let mut terms = TradingTerms::new(&request.symbol)?;
        for fee in &scenario.fees {
            terms.append_fee(fee.clone())?;
        }
        for tier in &scenario.tiers {
            terms.append_tier(tier.clone())?;
        }
        for interval in &scenario.intervals {
            terms.append_interval(interval.clone())?;
        }
        let mut market = FoldCandidateState::new(fold, current, previous, request)?;
        market.register_entry_scenario(scenario.entry.clone());
        let funding = if let Some(clock) = scenario.funding_clock.clone() {
            market.register_funding_clock(current, clock)?;
            Some(FoldFundingState::new())
        } else {
            None
        };
        Ok(Self {
            market,
            fold: SelectionFold::new(fold.window().partition)?,
            scenario,
            terms,
            resolution,
            reduction,
            funding,
            phase: OpeningState::Flat,
        })
    }

    pub(crate) fn source_header(&self) -> &FoldCandidateHeader {
        self.market.header()
    }

    pub(crate) fn scenario(&self) -> &FoldOpeningScenario {
        &self.scenario
    }

    pub(crate) fn phase(&self) -> FoldOpeningPhase {
        match self.phase {
            OpeningState::Flat => FoldOpeningPhase::Flat,
            OpeningState::Pending(_) => FoldOpeningPhase::Pending,
            OpeningState::Open(_)
                if self
                    .reduction
                    .as_ref()
                    .is_some_and(FoldReductionState::pending) =>
            {
                FoldOpeningPhase::ReductionUnresolved
            }
            OpeningState::Open(_) => FoldOpeningPhase::OpenUnresolved,
        }
    }

    pub(crate) fn position(&self) -> Option<&ScreenOpenPosition> {
        match &self.phase {
            OpeningState::Open(open) => open.position.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn observe(&mut self, start_ms: u64) -> Result<FoldOpeningObservation, Error> {
        if self
            .reduction
            .as_ref()
            .is_some_and(FoldReductionState::requires_resolution)
        {
            return Err(Error::InvalidScreen);
        }
        let exposure = match self.phase {
            OpeningState::Flat => TrendExposure::Flat,
            OpeningState::Pending(_) => return Err(Error::InvalidScreen),
            OpeningState::Open(_) => TrendExposure::Unknown,
        };
        let row = self
            .market
            .observe_internal(start_ms, self.scenario.costs.as_ref(), exposure)?;
        let sizing = if let Some(candidate) = &row.archive {
            self.resolution.check_next(candidate.row.decision_at_ms)?;
            if candidate.row.candidate.is_some() {
                if exposure != TrendExposure::Flat
                    || row.timing != FoldEntryDecision::EligibleTimingOnly
                {
                    return Err(Error::InvalidScreen);
                }
                let capital = flat_capital(&self.scenario.account, candidate.row.decision_at_ms);
                let sizing = size::evaluate(ScreenSizingRequest {
                    candidate: ScreenSizingCandidate::Archive {
                        header: self.market.archive_header(),
                        row: candidate,
                    },
                    spec: self.scenario.spec.as_ref(),
                    terms: &self.terms,
                    capital: Some(&capital),
                })?;
                if sizing.disposition == ScreenSizingDisposition::ConditionalQuantity {
                    self.resolution.accept(&candidate.row)?;
                    self.phase = OpeningState::Pending(Box::new(sizing.clone()));
                }
                Some(sizing)
            } else {
                None
            }
        } else {
            None
        };
        let reduction = match (&self.phase, &mut self.reduction) {
            (OpeningState::Open(open), Some(reduction)) => {
                Some(reduction.observe(open, &row, &self.market.header().current.request)?)
            }
            _ => None,
        };
        let funding = match (&self.phase, &mut self.funding, &row.archive) {
            (OpeningState::Open(open), Some(funding), Some(_)) => Some(funding.observe(
                self.market.archive(),
                open,
                reduction.as_ref(),
                row.expected_end_ms,
                row.planned_decision_at_ms,
            )?),
            _ => None,
        };
        Ok(FoldOpeningObservation {
            model_version: "F1-fold-opening-observation-v1",
            candidate: row.isolated(),
            sizing,
            reduction,
            funding,
            phase: self.phase(),
            confirmation_eligible: false,
        })
    }

    pub(crate) fn resolve_reduction(
        &mut self,
        as_of_ms: u64,
    ) -> Result<super::FoldReductionResolution, Error> {
        let window = self.fold.window();
        if as_of_ms >= window.end_exclusive_ms
            || as_of_ms > self.market.header().current.request.run_as_of_ms
        {
            return Err(Error::InvalidValidationTiming);
        }
        let OpeningState::Open(open) = &self.phase else {
            return Err(Error::InvalidScreen);
        };
        self.reduction
            .as_mut()
            .ok_or(Error::InvalidScreen)?
            .resolve(open, as_of_ms, window.max_close_latency_ms)
    }

    pub(crate) fn resolve(&mut self, as_of_ms: u64) -> Result<FoldOpeningResolution, Error> {
        if as_of_ms >= self.fold.window().end_exclusive_ms
            || as_of_ms > self.market.header().current.request.run_as_of_ms
        {
            return Err(Error::InvalidValidationTiming);
        }
        let OpeningState::Pending(sizing) = &self.phase else {
            return Err(Error::InvalidScreen);
        };
        let entry = self.resolution.resolve(ScreenEntryInput {
            as_of_ms,
            price: None,
        })?;
        let (position, outcome_timing) = if entry.outcome == ScreenEntryOutcome::Conditional {
            let position = open_geometry(sizing, &entry)?;
            let timing = self.fold.assess_outcome(FoldOutcomeTiming {
                entry: FoldEntryTiming {
                    signal_close_ms: position.signal_effective_ms,
                    decision_at_ms: position.entry_decision_ms,
                },
                first_fill: FoldTimestamp {
                    effective_at_ms: position.first_fill_effective_ms,
                    available_at_ms: position.first_fill_available_ms,
                },
                exit: None,
            })?;
            if timing != FoldOutcomeDecision::ExcludedUnresolved {
                return Err(Error::InvalidValidationTiming);
            }
            (Some(position), Some(timing))
        } else {
            (None, None)
        };
        let phase = match entry.outcome {
            ScreenEntryOutcome::Pending => FoldOpeningPhase::Pending,
            ScreenEntryOutcome::Conditional => FoldOpeningPhase::OpenUnresolved,
            _ => FoldOpeningPhase::Flat,
        };
        let report = FoldOpeningResolution {
            model_version: "F1-fold-opening-resolution-v1",
            entry,
            sizing: (**sizing).clone(),
            position,
            outcome_timing,
            phase,
            confirmation_eligible: false,
        };
        match phase {
            FoldOpeningPhase::Pending => {}
            FoldOpeningPhase::Flat => self.phase = OpeningState::Flat,
            FoldOpeningPhase::OpenUnresolved => {
                self.phase = OpeningState::Open(Box::new(report.clone()))
            }
            FoldOpeningPhase::ReductionUnresolved => return Err(Error::InvalidScreen),
        }
        Ok(report)
    }
}
