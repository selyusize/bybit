use super::{
    FoldOpeningResolution, FoldReductionReport, ScreenArchiveFundingCashRange,
    ScreenArchiveFundingClock, ScreenArchiveFundingMarkBar, ScreenArchiveSource,
    ScreenArchiveUnknown, ScreenOpenPosition,
    archive::ArchiveState,
    funding::{FundingWindow, WINDOW_MS, cash_range},
};
use crate::{Error, simulation::entity::protection::HOLD_MS};
use rust_decimal::Decimal;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldFundingExposure {
    ConditionalFull,
    BoundaryInclusionUnknown,
    BeforeConditionalOpen,
    AfterConditionalClose,
    ReductionUnresolved,
    HoldingBoundaryUnmodeled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldFundingSettlement {
    pub settlement_ms: u64,
    pub inclusion_from_ms: u64,
    pub inclusion_through_ms: u64,
    pub exposure: FoldFundingExposure,
    pub conditional_close_effective_ms: Option<u64>,
    pub settled_rate: Option<Decimal>,
    pub rate_source: Option<ScreenArchiveSource>,
    pub rate_unknown: Option<ScreenArchiveUnknown>,
    pub rate_exceeds_frozen_bound: Option<bool>,
    pub mark_bars: Vec<ScreenArchiveFundingMarkBar>,
    pub mark_minimum: Option<Decimal>,
    pub mark_maximum: Option<Decimal>,
    pub conditional_cash_range: Option<ScreenArchiveFundingCashRange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldUnexpectedFunding {
    pub settlement_ms: u64,
    pub settled_rate: Option<Decimal>,
    pub rate_source: Option<ScreenArchiveSource>,
    pub rate_unknown: Option<ScreenArchiveUnknown>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldFundingBatch {
    pub model_version: &'static str,
    pub clock: ScreenArchiveFundingClock,
    pub model_as_of_ms: u64,
    pub settlements: Vec<FoldFundingSettlement>,
    pub unexpected: Vec<FoldUnexpectedFunding>,
    pub next_expected_settlement_ms: Option<u64>,
    pub conditional_on_survival: bool,
    pub assumption: &'static str,
    pub schedule_verified: bool,
    pub money_applied: bool,
    pub confirmation_eligible: bool,
}

pub(super) struct FoldFundingState {
    next_index: usize,
    next_unexpected_start_ms: Option<u64>,
}

#[derive(Clone, Copy)]
enum ReductionTiming {
    None,
    Unresolved(u64),
    ConditionalClose(u64),
}

impl ReductionTiming {
    fn from_report(
        report: Option<&FoldReductionReport>,
        position: &ScreenOpenPosition,
        as_of_ms: u64,
    ) -> Result<Self, Error> {
        let Some(report) = report else {
            return Ok(Self::None);
        };
        let Some(intent) = &report.intent else {
            return Ok(Self::None);
        };
        if intent.quantity != position.quantity
            || intent.signal_close_ms != position.signal_effective_ms
            || !intent.reduce_only
            || intent.observed_at_ms > as_of_ms
        {
            return Err(Error::InvalidScreen);
        }
        let Some(fill) = report.resolution.as_ref().and_then(|r| r.fill.as_ref()) else {
            return Ok(Self::Unresolved(intent.earliest_model_action_ms));
        };
        if fill.quantity != position.quantity
            || fill.conditional_remaining_quantity != Decimal::ZERO
            || fill.modeled_effective_ms != intent.earliest_model_action_ms
            || fill.model_available_ms < fill.modeled_effective_ms
            || fill.model_available_ms > as_of_ms
        {
            return Err(Error::InvalidScreen);
        }
        Ok(Self::ConditionalClose(fill.modeled_effective_ms))
    }

    fn close(self) -> Option<u64> {
        match self {
            Self::ConditionalClose(at) => Some(at),
            _ => None,
        }
    }

    fn exposure(
        self,
        position: &ScreenOpenPosition,
        from: u64,
        through: u64,
    ) -> Result<FoldFundingExposure, Error> {
        if position.first_fill_effective_ms > through {
            return Ok(FoldFundingExposure::BeforeConditionalOpen);
        }
        if self.close().is_some_and(|at| at < from) {
            return Ok(FoldFundingExposure::AfterConditionalClose);
        }
        let hold = position
            .first_fill_effective_ms
            .checked_add(HOLD_MS)
            .ok_or(Error::Arithmetic)?;
        if hold < from {
            return Ok(FoldFundingExposure::HoldingBoundaryUnmodeled);
        }
        if matches!(self,Self::Unresolved(at) if at<=through) {
            return Ok(FoldFundingExposure::ReductionUnresolved);
        }
        if position.first_fill_effective_ms >= from
            || position.first_fill_available_ms >= from
            || hold <= through
            || self.close().is_some_and(|at| at <= through)
        {
            return Ok(FoldFundingExposure::BoundaryInclusionUnknown);
        }
        Ok(FoldFundingExposure::ConditionalFull)
    }
}

impl FoldFundingState {
    pub(super) fn new() -> Self {
        Self {
            next_index: 0,
            next_unexpected_start_ms: None,
        }
    }

    pub(super) fn observe(
        &mut self,
        archive: &ArchiveState<'_>,
        open: &FoldOpeningResolution,
        reduction: Option<&FoldReductionReport>,
        batch_end_ms: u64,
        as_of_ms: u64,
    ) -> Result<FoldFundingBatch, Error> {
        let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
        let schedule = open.sizing.funding.as_ref().ok_or(Error::InvalidScreen)?;
        let clock = archive
            .header()
            .funding_clock
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let timing = ReductionTiming::from_report(reduction, position, as_of_ms)?;
        let mut settlements = Vec::new();
        for &settlement in schedule.settlement_times_ms.iter().skip(self.next_index) {
            let Some(window) = FundingWindow::ready(archive, settlement, batch_end_ms, as_of_ms)?
            else {
                break;
            };
            let exposure = timing.exposure(position, window.from, window.through)?;
            let mut r = FoldFundingSettlement {
                settlement_ms: settlement,
                inclusion_from_ms: window.from,
                inclusion_through_ms: window.through,
                exposure,
                conditional_close_effective_ms: timing.close(),
                settled_rate: None,
                rate_source: None,
                rate_unknown: None,
                rate_exceeds_frozen_bound: None,
                mark_bars: Vec::new(),
                mark_minimum: None,
                mark_maximum: None,
                conditional_cash_range: None,
            };
            if !matches!(
                exposure,
                FoldFundingExposure::BeforeConditionalOpen
                    | FoldFundingExposure::AfterConditionalClose
            ) {
                let evidence = window.project(archive, settlement, as_of_ms)?;
                r.settled_rate = evidence.rate.rate;
                r.rate_exceeds_frozen_bound = evidence
                    .rate
                    .rate
                    .map(|rate| rate.abs() > schedule.absolute_rate_bound);
                r.rate_source = evidence.rate.source;
                r.rate_unknown = evidence.rate.unknown;
                r.mark_bars = evidence.bars;
                r.mark_minimum = evidence.minimum;
                r.mark_maximum = evidence.maximum;
                if matches!(
                    exposure,
                    FoldFundingExposure::ConditionalFull
                        | FoldFundingExposure::BoundaryInclusionUnknown
                ) {
                    r.conditional_cash_range = cash_range(
                        position,
                        r.settled_rate,
                        r.mark_minimum,
                        r.mark_maximum,
                        exposure == FoldFundingExposure::BoundaryInclusionUnknown,
                    )?;
                }
            }
            settlements.push(r);
        }
        self.next_index = self
            .next_index
            .checked_add(settlements.len())
            .ok_or(Error::Arithmetic)?;
        let mut until = as_of_ms
            .checked_sub(clock.rate_delay_ms)
            .and_then(|v| v.checked_add(1))
            .ok_or(Error::Arithmetic)?
            .min(batch_end_ms)
            .min(schedule.until_exclusive_ms);
        if let Some(close) = timing.close() {
            until = until.min(close.checked_add(WINDOW_MS + 1).ok_or(Error::Arithmetic)?);
        }
        let start = self.next_unexpected_start_ms.unwrap_or(schedule.from_ms);
        let mut unexpected = Vec::new();
        if until > start {
            for at in archive.settled_times(start, until) {
                if schedule.settlement_times_ms.binary_search(&at).is_ok()
                    || at.checked_add(WINDOW_MS).ok_or(Error::Arithmetic)?
                        < position.first_fill_effective_ms
                {
                    continue;
                }
                let p = archive.funding_rate(at, as_of_ms)?;
                unexpected.push(FoldUnexpectedFunding {
                    settlement_ms: at,
                    settled_rate: p.rate,
                    rate_source: p.source,
                    rate_unknown: p.unknown,
                });
            }
            self.next_unexpected_start_ms = Some(until);
        }
        Ok(FoldFundingBatch {
            model_version: "F1-fold-funding-assumed-v1",
            clock: clock.clone(),
            model_as_of_ms: as_of_ms,
            settlements,
            unexpected,
            next_expected_settlement_ms: schedule.settlement_times_ms.get(self.next_index).copied(),
            conditional_on_survival: true,
            assumption: "one_registered_path_full_quantity_until_conditional_model_close_not_trigger_time_frozen_schedule_ohlc_not_exact_mark",
            schedule_verified: false,
            money_applied: false,
            confirmation_eligible: false,
        })
    }
}
