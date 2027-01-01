use super::{
    ScreenArchiveExitReason, ScreenArchivePositionResolution, ScreenArchiveReport,
    ScreenArchiveSource, ScreenArchiveTriggerWindow, ScreenArchiveUnknown, ScreenBarReport,
    ScreenBarRequest, ScreenLiquidation, ScreenOpenPosition, ScreenStatus, screen, size,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind, CandleValues},
        dataset::DatasetAvailability,
        decimal_grid::multiply,
        lot_cost::sub,
        protection::HOLD_MS,
    },
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveMarkGapReason {
    PartialEntryHour,
    PartialEntryMinute,
    HoldingBoundaryUnmodeled,
    MissingFromSnapshot,
    ModeledUnavailable,
    Excluded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveMarkGap {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub reason: ScreenArchiveMarkGapReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveMarkVariantStatus {
    Unobserved,
    NoTrigger,
    FirstConditionalTrigger,
    AfterConditionalTrigger,
    ProfitTargetUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveMarkVariant {
    pub status: ScreenArchiveMarkVariantStatus,
    pub first_conditional_trigger_start_ms: Option<u64>,
    pub first_trigger_window: Option<ScreenArchiveTriggerWindow>,
    pub bar: Option<ScreenBarReport>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveMarkReport {
    pub model_version: &'static str,
    pub signal_effective_ms: u64,
    pub interval: CandleInterval,
    pub expected_start_ms: u64,
    pub expected_end_ms: u64,
    pub model_as_of_ms: u64,
    pub mark_source: Option<ScreenArchiveSource>,
    pub mark_source_unknown: Option<ScreenArchiveUnknown>,
    pub unknown_interval: Option<ScreenArchiveMarkGap>,
    pub unknown_bar_count: u64,
    pub unknown_bar_ms: u64,
    pub f1: ScreenArchiveMarkVariant,
    pub f2: ScreenArchiveMarkVariant,
    pub conditional_on_survival: bool,
    pub survival_assumption: &'static str,
    pub risk_path_verified: bool,
    pub execution_verified: bool,
    pub funding_included: bool,
    pub confirmation_eligible: bool,
}

pub(super) struct ArchiveMarkState {
    next_start_ms: u64,
    interval: CandleInterval,
    unknown_bar_count: u64,
    unknown_bar_ms: u64,
    f1_trigger: Option<ScreenArchiveTriggerWindow>,
    f2_trigger: Option<ScreenArchiveTriggerWindow>,
}

pub(super) struct MarkSlice<'a> {
    pub(super) symbol: &'a str,
    pub(super) interval: CandleInterval,
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) as_of_ms: u64,
    pub(super) source: Option<&'a ScreenArchiveSource>,
    pub(super) unknown: Option<ScreenArchiveUnknown>,
    pub(super) candle: Option<&'a Candle>,
}

fn gap_reason(
    position: &ScreenOpenPosition,
    row: &MarkSlice<'_>,
) -> Result<Option<ScreenArchiveMarkGapReason>, Error> {
    if position.first_fill_available_ms > row.start {
        return Ok(Some(match row.interval {
            CandleInterval::Hour => ScreenArchiveMarkGapReason::PartialEntryHour,
            CandleInterval::Minute => ScreenArchiveMarkGapReason::PartialEntryMinute,
        }));
    }
    let holding_deadline = position
        .first_fill_effective_ms
        .checked_add(HOLD_MS)
        .ok_or(Error::Arithmetic)?;
    if row.end > holding_deadline {
        return Ok(Some(ScreenArchiveMarkGapReason::HoldingBoundaryUnmodeled));
    }
    match (row.source, row.candle, row.unknown) {
        (Some(_), Some(_), None) => Ok(None),
        (None, None, Some(reason)) => Ok(Some(match reason {
            ScreenArchiveUnknown::MissingFromSnapshot => {
                ScreenArchiveMarkGapReason::MissingFromSnapshot
            }
            ScreenArchiveUnknown::ModeledUnavailable => {
                ScreenArchiveMarkGapReason::ModeledUnavailable
            }
            ScreenArchiveUnknown::Excluded => ScreenArchiveMarkGapReason::Excluded,
        })),
        _ => Err(Error::InvalidScreen),
    }
}

pub(super) fn hourly_candle(row: &ScreenArchiveReport) -> Result<Candle, Error> {
    let b = row.row.mark.as_ref().ok_or(Error::InvalidScreen)?;
    let source = row.mark_source.as_ref().ok_or(Error::InvalidScreen)?;
    if b.start_ms != source.record.start_ms
        || b.effective_at_ms != source.record.effective_at_ms
        || b.available_at_ms != source.modeled_available_at_ms
        || b.available_at_ms > row.row.decision_at_ms
    {
        return Err(Error::InvalidScreen);
    }
    Ok(Candle {
        start_ms: b.start_ms,
        effective_at_ms: b.effective_at_ms,
        available_at_ms: b.available_at_ms,
        receipt: b.receipt.clone(),
        values: CandleValues {
            open: b.open,
            high: b.high,
            low: b.low,
            close: b.close,
            volume_base: None,
            turnover_quote: None,
        },
    })
}

fn variant(
    open: &ScreenArchivePositionResolution,
    row: &MarkSlice<'_>,
    position: &ScreenOpenPosition,
    bar: Option<&Candle>,
    first_trigger: &mut Option<ScreenArchiveTriggerWindow>,
    available: bool,
) -> Result<ScreenArchiveMarkVariant, Error> {
    let mut result = ScreenArchiveMarkVariant {
        status: ScreenArchiveMarkVariantStatus::Unobserved,
        first_conditional_trigger_start_ms: first_trigger.map(|w| w.start_ms),
        first_trigger_window: *first_trigger,
        bar: None,
    };
    if !available {
        result.status = ScreenArchiveMarkVariantStatus::ProfitTargetUnavailable;
        return Ok(result);
    }
    if first_trigger.is_some() {
        result.status = ScreenArchiveMarkVariantStatus::AfterConditionalTrigger;
        return Ok(result);
    }
    let Some(bar) = bar else { return Ok(result) };
    let costs = open
        .sizing
        .candidate
        .costs
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    let lot = open.sizing.selected.as_ref().ok_or(Error::InvalidScreen)?;
    let mut report = screen::evaluate(ScreenBarRequest {
        symbol: row.symbol,
        availability: DatasetAvailability::RestReceipt,
        kind: CandleKind::Mark,
        interval: row.interval,
        expected_start_ms: row.start,
        as_of_ms: row.as_of_ms,
        bar: Some(bar),
        position,
        costs: Some(costs),
        liquidation: &ScreenLiquidation::Unknown,
    })?;
    if report.status != ScreenStatus::ScenarioOnly
        || report.paths.len() != 2
        || report.conditional_fee_only_range.is_some()
        || report.liquidation_touched.is_some()
    {
        return Err(Error::InvalidScreen);
    }
    report.model_version = match row.interval {
        CandleInterval::Hour => "F1-screen-archive-hour-path-assumed-v1",
        CandleInterval::Minute => "F1-screen-archive-minute-path-assumed-v1",
    };
    report.liquidation_assumption = "unknown_dynamic_boundary_not_sizing_proxy";
    for path in &mut report.paths {
        if let Some(cash) = &mut path.cash {
            cash.opening_fee = lot.open_fee;
            cash.closing_fee = size::fee(
                multiply(cash.proxy_exit_price, position.quantity)?,
                costs.close_fee_rate,
            )?;
            cash.pnl_after_fees_before_funding =
                sub(sub(cash.gross_pnl, cash.opening_fee)?, cash.closing_fee)?;
        }
    }
    let triggered = report.paths.iter().filter(|p| p.trigger.is_some()).count();
    match triggered {
        0 => result.status = ScreenArchiveMarkVariantStatus::NoTrigger,
        2 => {
            result.status = ScreenArchiveMarkVariantStatus::FirstConditionalTrigger;
            *first_trigger = Some(ScreenArchiveTriggerWindow {
                start_ms: row.start,
                end_exclusive_ms: row.end,
                reason: ScreenArchiveExitReason::MarkPath,
            });
            result.first_conditional_trigger_start_ms = Some(row.start);
            result.first_trigger_window = *first_trigger;
        }
        _ => return Err(Error::InvalidScreen),
    }
    result.bar = Some(report);
    Ok(result)
}

impl ArchiveMarkState {
    pub(super) fn new(position: &ScreenOpenPosition, interval: CandleInterval) -> Self {
        Self {
            next_start_ms: position.signal_effective_ms,
            interval,
            unknown_bar_count: 0,
            unknown_bar_ms: 0,
            f1_trigger: None,
            f2_trigger: None,
        }
    }

    pub(super) fn trigger_windows(
        &self,
    ) -> (
        Option<ScreenArchiveTriggerWindow>,
        Option<ScreenArchiveTriggerWindow>,
    ) {
        (self.f1_trigger, self.f2_trigger)
    }

    pub(super) fn record_timed_exit(
        &mut self,
        f1: Option<ScreenArchiveTriggerWindow>,
        f2: Option<ScreenArchiveTriggerWindow>,
    ) -> Result<(), Error> {
        if (f1.is_some() && self.f1_trigger.is_some())
            || (f2.is_some() && self.f2_trigger.is_some())
            || [f1, f2].into_iter().flatten().any(|w| {
                w.start_ms >= w.end_exclusive_ms || w.reason == ScreenArchiveExitReason::MarkPath
            })
        {
            return Err(Error::InvalidScreen);
        }
        self.f1_trigger = self.f1_trigger.or(f1);
        self.f2_trigger = self.f2_trigger.or(f2);
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        open: &ScreenArchivePositionResolution,
        row: &MarkSlice<'_>,
    ) -> Result<ScreenArchiveMarkReport, Error> {
        let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
        let start = row.start;
        let end = row.end;
        if start != self.next_start_ms
            || row.interval != self.interval
            || end.checked_sub(start) != Some(self.interval.milliseconds())
            || row.as_of_ms < end
            || row.symbol != open.sizing.candidate.symbol
        {
            return Err(Error::InvalidScreen);
        }
        let gap = gap_reason(position, row)?.map(|reason| ScreenArchiveMarkGap {
            start_ms: start,
            end_exclusive_ms: end,
            reason,
        });
        let bar = if gap.is_none() {
            let b = row.candle.ok_or(Error::InvalidScreen)?;
            let source = row.source.ok_or(Error::InvalidScreen)?;
            if b.start_ms != start
                || b.effective_at_ms != end
                || source.record.start_ms != start
                || source.record.effective_at_ms != end
                || b.available_at_ms != source.modeled_available_at_ms
                || b.available_at_ms > row.as_of_ms
            {
                return Err(Error::InvalidScreen);
            }
            Some(b)
        } else {
            None
        };
        let unknown_bar_count = self
            .unknown_bar_count
            .checked_add(u64::from(gap.is_some()))
            .ok_or(Error::Arithmetic)?;
        let unknown_bar_ms = self
            .unknown_bar_ms
            .checked_add(if gap.is_some() { end - start } else { 0 })
            .ok_or(Error::Arithmetic)?;
        let mut f1_start = self.f1_trigger;
        let mut f2_start = self.f2_trigger;
        let f1 = variant(open, row, position, bar, &mut f1_start, true)?;
        let mut f2_position = position.clone();
        f2_position.profit = open
            .entry
            .entry
            .entry
            .as_ref()
            .ok_or(Error::InvalidScreen)?
            .f2_profit;
        let f2 = variant(
            open,
            row,
            &f2_position,
            bar,
            &mut f2_start,
            f2_position.profit.is_some(),
        )?;
        self.next_start_ms = end;
        self.unknown_bar_count = unknown_bar_count;
        self.unknown_bar_ms = unknown_bar_ms;
        self.f1_trigger = f1_start;
        self.f2_trigger = f2_start;
        Ok(ScreenArchiveMarkReport {
            model_version: match self.interval {
                CandleInterval::Hour => "F1-F2-screen-archive-hour-position-path-assumed-v1",
                CandleInterval::Minute => "F1-F2-screen-archive-minute-position-path-assumed-v1",
            },
            interval: self.interval,
            signal_effective_ms: position.signal_effective_ms,
            expected_start_ms: start,
            expected_end_ms: end,
            model_as_of_ms: row.as_of_ms,
            mark_source: row.source.cloned(),
            mark_source_unknown: row.unknown,
            unknown_interval: gap,
            unknown_bar_count,
            unknown_bar_ms,
            f1,
            f2,
            conditional_on_survival: true,
            survival_assumption: "conditional_on_survival_through_unobserved_path_no_earlier_liquidation_or_other_exit",
            risk_path_verified: false,
            execution_verified: false,
            funding_included: false,
            confirmation_eligible: false,
        })
    }
}
