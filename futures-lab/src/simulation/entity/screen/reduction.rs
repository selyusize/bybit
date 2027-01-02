use super::{
    FoldCandidateObservation, FoldOpeningResolution, ScreenArchiveRequest, ScreenArchiveSource,
    ScreenArchiveUnknown, ScreenBarRequest, ScreenLatency, ScreenLiquidation, ScreenPathOrder,
    ScreenStatus, ScreenTrigger, mark,
    reduction_price::{FoldReductionPricingScenario, FoldReductionResolution, ReductionPriceState},
    screen,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::{CandleInterval, CandleKind},
        dataset::DatasetAvailability,
        protection::HOLD_MS,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldReductionVariant {
    F1,
    F2,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoldReductionScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub variant: FoldReductionVariant,
    pub path: ScreenPathOrder,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<FoldReductionPricingScenario>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldReductionStatus {
    UnknownInterval,
    NoTrigger,
    FirstIntent,
    PriorIntentUnresolved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldReductionUnknown {
    PartialEntryHour,
    HoldingBoundaryUnmodeled,
    OutsideFold,
    MissingFromSnapshot,
    ModeledUnavailable,
    Excluded,
    ProfitTargetUnavailable,
    ActionTimeUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldReductionIntent {
    pub signal_close_ms: u64,
    pub quantity: Decimal,
    pub reduce_only: bool,
    pub stop: Decimal,
    pub trigger: ScreenTrigger,
    pub observed_at_ms: u64,
    pub earliest_model_action_ms: u64,
    pub mark_source: ScreenArchiveSource,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldReductionReport {
    pub model_version: &'static str,
    pub scenario: FoldReductionScenario,
    pub status: FoldReductionStatus,
    pub unknown: Option<FoldReductionUnknown>,
    pub unknown_bar_count: u64,
    pub intent: Option<FoldReductionIntent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<FoldReductionResolution>,
    pub conditional_on_survival: bool,
    pub assumption: &'static str,
    pub risk_path_verified: bool,
    pub execution_verified: bool,
    pub confirmation_eligible: bool,
}

pub(super) struct FoldReductionState {
    scenario: FoldReductionScenario,
    intent: Option<FoldReductionIntent>,
    unknown_bar_count: u64,
    pricing: Option<ReductionPriceState>,
}

impl FoldReductionState {
    pub(super) fn new(scenario: FoldReductionScenario, cutoff: u64) -> Result<Self, Error> {
        if !screen::receipt(&scenario.source_ref)
            || scenario.registered_at_ms == 0
            || scenario.registered_at_ms > cutoff
        {
            return Err(Error::InvalidScreen);
        }
        let pricing = scenario
            .pricing
            .clone()
            .map(|s| ReductionPriceState::new(s, cutoff))
            .transpose()?;
        Ok(Self {
            scenario,
            intent: None,
            unknown_bar_count: 0,
            pricing,
        })
    }

    pub(super) fn pending(&self) -> bool {
        self.intent.is_some()
    }

    pub(super) fn requires_resolution(&self) -> bool {
        self.pricing
            .as_ref()
            .is_some_and(ReductionPriceState::requires_resolution)
    }

    pub(super) fn resolve(
        &mut self,
        open: &FoldOpeningResolution,
        as_of_ms: u64,
        max_latency_ms: u64,
    ) -> Result<FoldReductionResolution, Error> {
        let intent = self.intent.as_ref().ok_or(Error::InvalidScreen)?;
        self.pricing.as_mut().ok_or(Error::InvalidScreen)?.resolve(
            open,
            intent,
            as_of_ms,
            max_latency_ms,
        )
    }

    fn unknown(&mut self, reason: FoldReductionUnknown) -> Result<FoldReductionReport, Error> {
        self.unknown_bar_count = self
            .unknown_bar_count
            .checked_add(1)
            .ok_or(Error::Arithmetic)?;
        Ok(self.report(FoldReductionStatus::UnknownInterval, Some(reason)))
    }

    fn report(
        &self,
        status: FoldReductionStatus,
        unknown: Option<FoldReductionUnknown>,
    ) -> FoldReductionReport {
        FoldReductionReport {
            model_version: "F1-fold-mark-reduction-intent-v1",
            scenario: self.scenario.clone(),
            status,
            unknown,
            unknown_bar_count: self.unknown_bar_count,
            intent: self.intent.clone(),
            resolution: self
                .pricing
                .as_ref()
                .and_then(ReductionPriceState::terminal)
                .cloned(),
            conditional_on_survival: true,
            assumption: "chosen_mark_path_observed_at_hour_close_no_verified_survival_or_fill",
            risk_path_verified: false,
            execution_verified: false,
            confirmation_eligible: false,
        }
    }

    pub(super) fn observe(
        &mut self,
        open: &FoldOpeningResolution,
        row: &FoldCandidateObservation,
        request: &ScreenArchiveRequest,
    ) -> Result<FoldReductionReport, Error> {
        if self.pending() {
            if self.requires_resolution()
                || self
                    .pricing
                    .as_ref()
                    .and_then(ReductionPriceState::terminal)
                    .is_some_and(|r| r.as_of_ms > row.planned_decision_at_ms)
            {
                return Err(Error::InvalidScreen);
            }
            return Ok(self.report(FoldReductionStatus::PriorIntentUnresolved, None));
        }
        let mut position = open.position.clone().ok_or(Error::InvalidScreen)?;
        if row.expected_start_ms < position.first_fill_available_ms {
            return self.unknown(FoldReductionUnknown::PartialEntryHour);
        }
        if row.expected_end_ms
            > position
                .first_fill_effective_ms
                .checked_add(HOLD_MS)
                .ok_or(Error::Arithmetic)?
        {
            return self.unknown(FoldReductionUnknown::HoldingBoundaryUnmodeled);
        }
        let Some(archive) = &row.archive else {
            return self.unknown(FoldReductionUnknown::OutsideFold);
        };
        if self.scenario.variant == FoldReductionVariant::F2 {
            position.profit = open
                .entry
                .entry
                .as_ref()
                .ok_or(Error::InvalidScreen)?
                .f2_profit;
            if position.profit.is_none() {
                return self.unknown(FoldReductionUnknown::ProfitTargetUnavailable);
            }
        }
        if let Some(reason) = archive.mark_unknown {
            return self.unknown(match reason {
                ScreenArchiveUnknown::MissingFromSnapshot => {
                    FoldReductionUnknown::MissingFromSnapshot
                }
                ScreenArchiveUnknown::ModeledUnavailable => {
                    FoldReductionUnknown::ModeledUnavailable
                }
                ScreenArchiveUnknown::Excluded => FoldReductionUnknown::Excluded,
            });
        }
        let bar = mark::hourly_candle(archive)?;
        let report = screen::evaluate(ScreenBarRequest {
            symbol: &request.symbol,
            availability: DatasetAvailability::RestReceipt,
            kind: CandleKind::Mark,
            interval: CandleInterval::Hour,
            expected_start_ms: row.expected_start_ms,
            as_of_ms: row.planned_decision_at_ms,
            bar: Some(&bar),
            position: &position,
            costs: None,
            liquidation: &ScreenLiquidation::Unknown,
        })?;
        if report.status != ScreenStatus::ScenarioOnly || report.paths.len() != 2 {
            return Err(Error::InvalidScreen);
        }
        let path = report
            .paths
            .into_iter()
            .find(|p| p.order == self.scenario.path)
            .ok_or(Error::InvalidScreen)?;
        let Some(trigger) = path.trigger else {
            return Ok(self.report(FoldReductionStatus::NoTrigger, None));
        };
        let observed_at_ms = row.planned_decision_at_ms;
        let latency = match request.latency {
            ScreenLatency::Ms250 => 250,
            ScreenLatency::Ms750 => 750,
            ScreenLatency::Ms2000 => 2000,
        };
        let earliest_model_action_ms = observed_at_ms
            .checked_add(latency)
            .ok_or(Error::Arithmetic)?;
        if earliest_model_action_ms >= request.end_exclusive_ms
            || earliest_model_action_ms > request.run_as_of_ms
        {
            return self.unknown(FoldReductionUnknown::ActionTimeUnavailable);
        }
        let intent = FoldReductionIntent {
            signal_close_ms: position.signal_effective_ms,
            quantity: position.quantity,
            reduce_only: true,
            stop: position.stop,
            trigger,
            observed_at_ms,
            earliest_model_action_ms,
            mark_source: archive.mark_source.clone().ok_or(Error::InvalidScreen)?,
        };
        if let Some(pricing) = &mut self.pricing {
            pricing.freeze(&intent, archive)?;
        }
        self.intent = Some(intent);
        Ok(self.report(FoldReductionStatus::FirstIntent, None))
    }
}
