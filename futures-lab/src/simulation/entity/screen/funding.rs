use super::{
    ScreenArchivePositionResolution, ScreenArchiveSource, ScreenArchiveTriggerWindow,
    ScreenArchiveUnknown, ScreenOpenPosition,
    archive::{ArchiveState, RateProjection},
    mark::ArchiveMarkState,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::CandleInterval, decimal_grid::multiply, ledger::PositionSide,
        protection::HOLD_MS,
    },
};
use rust_decimal::Decimal;
use serde::Serialize;

pub(super) const WINDOW_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveFundingExposure {
    ConditionalFull,
    BoundaryInclusionUnknown,
    BeforeConditionalOpen,
    EarlierConditionalTriggerUnresolved,
    HoldingBoundaryUnmodeled,
    ProfitTargetUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFundingCashRange {
    pub minimum: Decimal,
    pub maximum: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFundingVariant {
    pub exposure: ScreenArchiveFundingExposure,
    pub first_conditional_trigger_start_ms: Option<u64>,
    pub first_trigger_window: Option<ScreenArchiveTriggerWindow>,
    pub conditional_cash_range: Option<ScreenArchiveFundingCashRange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFundingMarkBar {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub source: Option<ScreenArchiveSource>,
    pub unknown: Option<ScreenArchiveUnknown>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFundingReport {
    pub model_version: &'static str,
    pub settlement_ms: u64,
    pub inclusion_from_ms: u64,
    pub inclusion_through_ms: u64,
    pub model_as_of_ms: u64,
    pub interval: CandleInterval,
    pub settled_rate: Option<Decimal>,
    pub rate_source: Option<ScreenArchiveSource>,
    pub rate_unknown: Option<ScreenArchiveUnknown>,
    pub rate_exceeds_frozen_bound: Option<bool>,
    pub mark_bars: Vec<ScreenArchiveFundingMarkBar>,
    pub mark_minimum: Option<Decimal>,
    pub mark_maximum: Option<Decimal>,
    pub f1: ScreenArchiveFundingVariant,
    pub f2: ScreenArchiveFundingVariant,
    pub conditional_on_survival: bool,
    pub assumption: &'static str,
    pub schedule_verified: bool,
    pub money_applied: bool,
    pub confirmation_eligible: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveUnexpectedFunding {
    pub settlement_ms: u64,
    pub model_as_of_ms: u64,
    pub settled_rate: Decimal,
    pub source: ScreenArchiveSource,
    pub confirmation_eligible: bool,
}

pub(super) struct ArchiveFundingState {
    next_index: usize,
    next_unexpected_start_ms: Option<u64>,
}

fn variant(
    position: &ScreenOpenPosition,
    trigger: Option<ScreenArchiveTriggerWindow>,
    from: u64,
    through: u64,
    available: bool,
) -> Result<ScreenArchiveFundingVariant, Error> {
    let hold = position
        .first_fill_effective_ms
        .checked_add(HOLD_MS)
        .ok_or(Error::Arithmetic)?;
    let exposure = if !available {
        ScreenArchiveFundingExposure::ProfitTargetUnavailable
    } else if position.first_fill_effective_ms > through {
        ScreenArchiveFundingExposure::BeforeConditionalOpen
    } else if hold < from {
        ScreenArchiveFundingExposure::HoldingBoundaryUnmodeled
    } else if let Some(trigger) = trigger.filter(|t| t.start_ms <= through) {
        if trigger.end_exclusive_ms <= from {
            ScreenArchiveFundingExposure::EarlierConditionalTriggerUnresolved
        } else {
            ScreenArchiveFundingExposure::BoundaryInclusionUnknown
        }
    } else if position.first_fill_effective_ms >= from
        || position.first_fill_available_ms >= from
        || hold <= through
    {
        ScreenArchiveFundingExposure::BoundaryInclusionUnknown
    } else {
        ScreenArchiveFundingExposure::ConditionalFull
    };
    Ok(ScreenArchiveFundingVariant {
        exposure,
        first_conditional_trigger_start_ms: trigger
            .filter(|t| t.start_ms <= through)
            .map(|t| t.start_ms),
        first_trigger_window: trigger.filter(|t| t.start_ms <= through),
        conditional_cash_range: None,
    })
}

pub(super) fn cash_range(
    position: &ScreenOpenPosition,
    rate: Option<Decimal>,
    minimum: Option<Decimal>,
    maximum: Option<Decimal>,
    include_zero: bool,
) -> Result<Option<ScreenArchiveFundingCashRange>, Error> {
    let (Some(rate), Some(low), Some(high)) = (rate, minimum, maximum) else {
        return Ok(None);
    };
    let signed = match position.side {
        PositionSide::Long => -rate,
        PositionSide::Short => rate,
    };
    let a = multiply(multiply(position.quantity, low)?, signed)?;
    let b = multiply(multiply(position.quantity, high)?, signed)?;
    let mut min = a.min(b);
    let mut max = a.max(b);
    if include_zero {
        min = min.min(Decimal::ZERO);
        max = max.max(Decimal::ZERO);
    }
    Ok(Some(ScreenArchiveFundingCashRange {
        minimum: min,
        maximum: max,
    }))
}

fn price_range(
    variant: &mut ScreenArchiveFundingVariant,
    position: &ScreenOpenPosition,
    rate: Option<Decimal>,
    minimum: Option<Decimal>,
    maximum: Option<Decimal>,
) -> Result<(), Error> {
    if matches!(
        variant.exposure,
        ScreenArchiveFundingExposure::ConditionalFull
            | ScreenArchiveFundingExposure::BoundaryInclusionUnknown
    ) {
        variant.conditional_cash_range = cash_range(
            position,
            rate,
            minimum,
            maximum,
            variant.exposure == ScreenArchiveFundingExposure::BoundaryInclusionUnknown,
        )?;
    }
    Ok(())
}

pub(super) struct FundingWindow {
    pub(super) from: u64,
    pub(super) through: u64,
    start: u64,
    end: u64,
    interval: CandleInterval,
}

pub(super) struct FundingEvidence {
    pub(super) rate: RateProjection,
    pub(super) bars: Vec<ScreenArchiveFundingMarkBar>,
    pub(super) minimum: Option<Decimal>,
    pub(super) maximum: Option<Decimal>,
}

impl FundingWindow {
    pub(super) fn ready(
        archive: &ArchiveState<'_>,
        settlement: u64,
        batch_end_ms: u64,
        as_of_ms: u64,
    ) -> Result<Option<Self>, Error> {
        let clock = archive
            .header()
            .funding_clock
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let (interval, mark_delay) = match &archive.header().minute_clock {
            Some(c) => (CandleInterval::Minute, c.mark_delay_ms),
            None => (
                CandleInterval::Hour,
                archive.header().request.clock.mark_delay_ms,
            ),
        };
        let duration = interval.milliseconds();
        let from = settlement.checked_sub(WINDOW_MS).ok_or(Error::Arithmetic)?;
        let through = settlement.checked_add(WINDOW_MS).ok_or(Error::Arithmetic)?;
        let start = from / duration * duration;
        let end = (through / duration * duration)
            .checked_add(duration)
            .ok_or(Error::Arithmetic)?;
        let ready = end.checked_add(mark_delay).ok_or(Error::Arithmetic)?.max(
            settlement
                .checked_add(clock.rate_delay_ms)
                .ok_or(Error::Arithmetic)?,
        );
        if end > batch_end_ms || ready > as_of_ms {
            return Ok(None);
        }
        Ok(Some(Self {
            from,
            through,
            start,
            end,
            interval,
        }))
    }

    pub(super) fn project(
        &self,
        archive: &ArchiveState<'_>,
        settlement: u64,
        as_of_ms: u64,
    ) -> Result<FundingEvidence, Error> {
        let rate = archive.funding_rate(settlement, as_of_ms)?;
        let duration = self.interval.milliseconds();
        let mut bars = Vec::new();
        let mut minimum: Option<Decimal> = None;
        let mut maximum: Option<Decimal> = None;
        let mut complete = true;
        for start in (self.start..self.end).step_by(duration as usize) {
            let p = archive.funding_mark_projection(start, self.interval, as_of_ms)?;
            if let Some(bar) = p.candle {
                minimum = Some(minimum.map_or(bar.values.low, |v| v.min(bar.values.low)));
                maximum = Some(maximum.map_or(bar.values.high, |v| v.max(bar.values.high)));
            } else {
                complete = false;
            }
            bars.push(ScreenArchiveFundingMarkBar {
                start_ms: start,
                end_exclusive_ms: start.checked_add(duration).ok_or(Error::Arithmetic)?,
                source: p.source,
                unknown: p.unknown,
            });
        }
        if !complete {
            minimum = None;
            maximum = None;
        }
        Ok(FundingEvidence {
            rate,
            bars,
            minimum,
            maximum,
        })
    }
}

impl ArchiveFundingState {
    pub(super) fn new() -> Self {
        Self {
            next_index: 0,
            next_unexpected_start_ms: None,
        }
    }

    pub(super) fn observe(
        &mut self,
        archive: &ArchiveState<'_>,
        open: &ScreenArchivePositionResolution,
        mark: &ArchiveMarkState,
        batch_end_ms: u64,
        as_of_ms: u64,
    ) -> Result<Vec<ScreenArchiveFundingReport>, Error> {
        let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
        let schedule = open.sizing.funding.as_ref().ok_or(Error::InvalidScreen)?;
        let (f1_trigger, f2_trigger) = mark.trigger_windows();
        let f2_available = open
            .entry
            .entry
            .entry
            .as_ref()
            .ok_or(Error::InvalidScreen)?
            .f2_profit
            .is_some();
        let mut reports = Vec::new();
        for &settlement in schedule.settlement_times_ms.iter().skip(self.next_index) {
            let Some(window) = FundingWindow::ready(archive, settlement, batch_end_ms, as_of_ms)?
            else {
                break;
            };
            let FundingEvidence {
                rate,
                bars,
                minimum,
                maximum,
            } = window.project(archive, settlement, as_of_ms)?;
            let from = window.from;
            let through = window.through;
            let interval = window.interval;
            let mut f1 = variant(position, f1_trigger, from, through, true)?;
            let mut f2 = variant(position, f2_trigger, from, through, f2_available)?;
            price_range(&mut f1, position, rate.rate, minimum, maximum)?;
            price_range(&mut f2, position, rate.rate, minimum, maximum)?;
            reports.push(ScreenArchiveFundingReport {
                model_version:"F1-F2-screen-archive-funding-assumed-v1",
                settlement_ms:settlement,inclusion_from_ms:from,inclusion_through_ms:through,model_as_of_ms:as_of_ms,
                interval,settled_rate:rate.rate,rate_source:rate.source,rate_unknown:rate.unknown,
                rate_exceeds_frozen_bound:rate.rate.map(|r| r.abs()>schedule.absolute_rate_bound),
                mark_bars:bars,mark_minimum:minimum,mark_maximum:maximum,f1,f2,
                conditional_on_survival:true,
                assumption:"frozen_schedule_not_verified_actual_schedule_full_position_if_survives_no_earlier_liquidation_or_other_exit_ohlc_window_not_exact_settlement_mark",
                schedule_verified:false,money_applied:false,confirmation_eligible:false,
            });
        }
        self.next_index = self
            .next_index
            .checked_add(reports.len())
            .ok_or(Error::Arithmetic)?;
        Ok(reports)
    }

    pub(super) fn unexpected(
        &mut self,
        archive: &ArchiveState<'_>,
        open: &ScreenArchivePositionResolution,
        batch_end_ms: u64,
        as_of_ms: u64,
    ) -> Result<Vec<ScreenArchiveUnexpectedFunding>, Error> {
        let schedule = open.sizing.funding.as_ref().ok_or(Error::InvalidScreen)?;
        let clock = archive
            .header()
            .funding_clock
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let start = self.next_unexpected_start_ms.unwrap_or(schedule.from_ms);
        let until = as_of_ms
            .checked_sub(clock.rate_delay_ms)
            .and_then(|v| v.checked_add(1))
            .ok_or(Error::Arithmetic)?
            .min(batch_end_ms)
            .min(schedule.until_exclusive_ms);
        if until <= start {
            return Ok(Vec::new());
        }
        let mut reports = Vec::new();
        for at in archive.settled_times(start, until) {
            if schedule.settlement_times_ms.binary_search(&at).is_ok() {
                continue;
            }
            let p = archive.funding_rate(at, as_of_ms)?;
            reports.push(ScreenArchiveUnexpectedFunding {
                settlement_ms: at,
                model_as_of_ms: as_of_ms,
                settled_rate: p.rate.ok_or(Error::InvalidScreen)?,
                source: p.source.ok_or(Error::InvalidScreen)?,
                confirmation_eligible: false,
            });
        }
        self.next_unexpected_start_ms = Some(until);
        Ok(reports)
    }

    pub(super) fn next_settlement(&self, open: &ScreenArchivePositionResolution) -> Option<u64> {
        open.sizing
            .funding
            .as_ref()?
            .settlement_times_ms
            .get(self.next_index)
            .copied()
    }
}
