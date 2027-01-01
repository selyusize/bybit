use super::{
    ScreenArchiveExitAction, ScreenArchiveExitScenario, ScreenArchiveFundingClock,
    ScreenArchiveFundingExposure, ScreenArchiveFundingReport, ScreenArchiveFundingVariant,
    ScreenArchiveMinuteClock, ScreenArchivePositionResolution, ScreenArchiveReport,
    ScreenArchiveSource, ScreenArchiveTriggerWindow, ScreenArchiveUnexpectedFunding,
    ScreenOpenPosition, archive::ArchiveState, exit, mark::ArchiveMarkState, screen::adverse_price,
    size,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::CandleInterval,
        decimal_grid::multiply,
        ledger::PositionSide,
        lot_cost::{add, sub},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

const DAY: u64 = 86_400_000;
const WEEK: u64 = 7 * DAY;
const FUZZ_MS: u64 = 5_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveFinancialScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub week_anchor_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveFinancialMode {
    pub minute_clock: Option<ScreenArchiveMinuteClock>,
    pub funding_clock: ScreenArchiveFundingClock,
    pub exit_scenario: ScreenArchiveExitScenario,
    pub financial_scenario: ScreenArchiveFinancialScenario,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveMoneyRange {
    pub minimum: Decimal,
    pub maximum: Decimal,
}

impl ScreenArchiveMoneyRange {
    fn point(value: Decimal) -> Self {
        Self {
            minimum: value,
            maximum: value,
        }
    }

    fn plus(self, other: Self) -> Result<Self, Error> {
        Ok(Self {
            minimum: add(self.minimum, other.minimum)?,
            maximum: add(self.maximum, other.maximum)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveFinanceUnknown {
    PriorConditionalExit,
    ProfitTargetUnavailable,
    FundingPending,
    FundingUnresolved,
    MarkUnknown,
    InvalidValuationProxy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveFinancialLimitStatus {
    Unknown,
    Below,
    PossibleBreach,
    AllOutcomesBreach,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFinancialLimit {
    pub baseline: Option<ScreenArchiveMoneyRange>,
    pub baseline_effective_ms: Option<u64>,
    pub threshold_fraction: Decimal,
    pub status: ScreenArchiveFinancialLimitStatus,
    pub latched: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFinancialValuation {
    pub mark_source: ScreenArchiveSource,
    pub proxy_close: Decimal,
    pub gross_pnl: Decimal,
    pub opening_fee: Decimal,
    pub closing_fee: Decimal,
    pub funding: ScreenArchiveMoneyRange,
    pub equity: ScreenArchiveMoneyRange,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFinancialVariant {
    pub valuation: Option<ScreenArchiveFinancialValuation>,
    pub unknown: Option<ScreenArchiveFinanceUnknown>,
    pub funding_accumulated: Option<ScreenArchiveMoneyRange>,
    pub daily: ScreenArchiveFinancialLimit,
    pub weekly: ScreenArchiveFinancialLimit,
    pub drawdown: ScreenArchiveFinancialLimit,
    pub sampled_peak: ScreenArchiveMoneyRange,
    pub unknown_valuation_seen: bool,
    pub action: Option<ScreenArchiveExitAction>,
    pub first_trigger: Option<ScreenArchiveTriggerWindow>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveFinancialReport {
    pub model_version: &'static str,
    pub scenario: ScreenArchiveFinancialScenario,
    pub effective_at_ms: u64,
    pub model_as_of_ms: u64,
    pub day_start_ms: u64,
    pub week_start_ms: u64,
    pub initial_balance: Decimal,
    pub f1: ScreenArchiveFinancialVariant,
    pub f2: ScreenArchiveFinancialVariant,
    pub conditional_on_survival: bool,
    pub assumption: &'static str,
    pub money_applied: bool,
    pub risk_path_verified: bool,
    pub confirmation_eligible: bool,
}

struct Period {
    start_ms: u64,
    baseline: Option<ScreenArchiveMoneyRange>,
    baseline_effective_ms: Option<u64>,
    latched: bool,
}

impl Period {
    fn new(start_ms: u64, initial: ScreenArchiveMoneyRange) -> Self {
        Self {
            start_ms,
            baseline: Some(initial),
            baseline_effective_ms: Some(start_ms),
            latched: false,
        }
    }

    fn roll(
        &mut self,
        start_ms: u64,
        effective: u64,
        first_fill: u64,
        initial: ScreenArchiveMoneyRange,
        equity: Option<ScreenArchiveMoneyRange>,
    ) {
        if self.start_ms != start_ms {
            self.start_ms = start_ms;
            self.baseline = if first_fill >= start_ms {
                Some(initial)
            } else {
                None
            };
            self.baseline_effective_ms = self.baseline.map(|_| start_ms);
        }
        if self.baseline.is_none() && effective == start_ms {
            self.baseline = equity;
            self.baseline_effective_ms = equity.map(|_| effective);
        }
    }

    fn report(
        &mut self,
        equity: Option<ScreenArchiveMoneyRange>,
        fraction: Decimal,
    ) -> Result<ScreenArchiveFinancialLimit, Error> {
        let status = limit_status(self.baseline, equity, fraction)?;
        self.latched |= breach(status);
        Ok(ScreenArchiveFinancialLimit {
            baseline: self.baseline,
            baseline_effective_ms: self.baseline_effective_ms,
            threshold_fraction: fraction,
            status,
            latched: self.latched,
        })
    }
}

struct Lane {
    funding: Option<ScreenArchiveMoneyRange>,
    daily: Period,
    weekly: Period,
    peak: ScreenArchiveMoneyRange,
    drawdown_latched: bool,
    unknown_seen: bool,
}

fn breach(status: ScreenArchiveFinancialLimitStatus) -> bool {
    matches!(
        status,
        ScreenArchiveFinancialLimitStatus::PossibleBreach
            | ScreenArchiveFinancialLimitStatus::AllOutcomesBreach
    )
}

fn limit_status(
    baseline: Option<ScreenArchiveMoneyRange>,
    equity: Option<ScreenArchiveMoneyRange>,
    fraction: Decimal,
) -> Result<ScreenArchiveFinancialLimitStatus, Error> {
    let (Some(b), Some(e)) = (baseline, equity) else {
        return Ok(ScreenArchiveFinancialLimitStatus::Unknown);
    };
    let remaining = sub(Decimal::ONE, fraction)?;
    Ok(
        if b.maximum <= Decimal::ZERO
            || e.maximum <= Decimal::ZERO
            || (b.minimum > Decimal::ZERO && e.maximum <= multiply(b.minimum, remaining)?)
        {
            ScreenArchiveFinancialLimitStatus::AllOutcomesBreach
        } else if b.minimum <= Decimal::ZERO
            || e.minimum <= Decimal::ZERO
            || e.minimum <= multiply(b.maximum, remaining)?
        {
            ScreenArchiveFinancialLimitStatus::PossibleBreach
        } else {
            ScreenArchiveFinancialLimitStatus::Below
        },
    )
}

impl Lane {
    fn new(initial: ScreenArchiveMoneyRange, day: u64, week: u64) -> Self {
        Self {
            funding: Some(ScreenArchiveMoneyRange::point(Decimal::ZERO)),
            daily: Period::new(day, initial),
            weekly: Period::new(week, initial),
            peak: initial,
            drawdown_latched: false,
            unknown_seen: false,
        }
    }

    fn credit(&mut self, v: &ScreenArchiveFundingVariant) -> Result<(), Error> {
        if v.exposure == ScreenArchiveFundingExposure::BeforeConditionalOpen {
            return Ok(());
        }
        self.funding = match (self.funding, v.conditional_cash_range.as_ref()) {
            (Some(sum), Some(g)) => Some(sum.plus(ScreenArchiveMoneyRange {
                minimum: g.minimum,
                maximum: g.maximum,
            })?),
            _ => None,
        };
        Ok(())
    }
}

pub(super) struct ArchiveFinancialState {
    f1: Lane,
    f2: Lane,
}

pub(super) struct FinancialInput<'a, 'b> {
    pub(super) archive: &'a ArchiveState<'b>,
    pub(super) open: &'a ScreenArchivePositionResolution,
    pub(super) row: &'a ScreenArchiveReport,
    pub(super) mark: &'a mut ArchiveMarkState,
    pub(super) funding: &'a [ScreenArchiveFundingReport],
    pub(super) next_funding_settlement_ms: Option<u64>,
    pub(super) unexpected: &'a [ScreenArchiveUnexpectedFunding],
}

struct Sample {
    source: ScreenArchiveSource,
    close: Decimal,
}

fn week_start(anchor: u64, at: u64) -> Result<u64, Error> {
    Ok(anchor + (at.checked_sub(anchor).ok_or(Error::InvalidScreen)? / WEEK) * WEEK)
}

fn mark_sample(input: &FinancialInput<'_, '_>) -> Result<Option<Sample>, Error> {
    let interval = if input.archive.header().minute_clock.is_some() {
        CandleInterval::Minute
    } else {
        CandleInterval::Hour
    };
    let start = input
        .row
        .row
        .expected_end_ms
        .checked_sub(interval.milliseconds())
        .ok_or(Error::Arithmetic)?;
    let p = input
        .archive
        .funding_mark_projection(start, interval, input.row.row.decision_at_ms)?;
    match (p.candle, p.source) {
        (Some(c), Some(source)) => Ok(Some(Sample {
            source,
            close: c.values.close,
        })),
        (None, None) => Ok(None),
        _ => Err(Error::InvalidScreen),
    }
}

fn valuation(
    open: &ScreenArchivePositionResolution,
    position: &ScreenOpenPosition,
    mark: &Sample,
    funding: ScreenArchiveMoneyRange,
) -> Result<Option<ScreenArchiveFinancialValuation>, Error> {
    let costs = open
        .sizing
        .candidate
        .costs
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    let spec = open.sizing.spec.as_ref().ok_or(Error::InvalidScreen)?;
    let lot = open.sizing.selected.as_ref().ok_or(Error::InvalidScreen)?;
    let buy = position.side == PositionSide::Short;
    let proxy = adverse_price(mark.close, costs.adverse_fraction, costs.tick_size, buy)?;
    let fraction = Decimal::new(5, 3);
    let limit = multiply(
        mark.close,
        if buy {
            add(Decimal::ONE, fraction)?
        } else {
            sub(Decimal::ONE, fraction)?
        },
    )?;
    if proxy <= Decimal::ZERO
        || proxy < spec.minimum_price
        || proxy > spec.maximum_price
        || (buy && proxy > limit)
        || (!buy && proxy < limit)
    {
        return Ok(None);
    }
    let notional = multiply(proxy, position.quantity)?;
    let gross = if buy {
        sub(lot.entry_notional, notional)?
    } else {
        sub(notional, lot.entry_notional)?
    };
    let fee = size::fee(notional, costs.close_fee_rate)?;
    let balance = add(
        open.account.initial_balance,
        sub(sub(gross, lot.open_fee)?, fee)?,
    )?;
    Ok(Some(ScreenArchiveFinancialValuation {
        mark_source: mark.source.clone(),
        proxy_close: proxy,
        gross_pnl: gross,
        opening_fee: lot.open_fee,
        closing_fee: fee,
        funding,
        equity: ScreenArchiveMoneyRange::point(balance).plus(funding)?,
    }))
}

struct LaneInput<'a> {
    open: &'a ScreenArchivePositionResolution,
    position: &'a ScreenOpenPosition,
    sample: Option<&'a Sample>,
    effective: u64,
    day_start: u64,
    week_start: u64,
    initial: ScreenArchiveMoneyRange,
    pending_funding: bool,
    prior: Option<ScreenArchiveTriggerWindow>,
    available: bool,
}

fn observe_lane(
    lane: &mut Lane,
    input: LaneInput<'_>,
) -> Result<ScreenArchiveFinancialVariant, Error> {
    let mut value = None;
    let unknown = if !input.available {
        Some(ScreenArchiveFinanceUnknown::ProfitTargetUnavailable)
    } else if input.prior.is_some() {
        Some(ScreenArchiveFinanceUnknown::PriorConditionalExit)
    } else if lane.funding.is_none() {
        Some(ScreenArchiveFinanceUnknown::FundingUnresolved)
    } else if input.pending_funding {
        Some(ScreenArchiveFinanceUnknown::FundingPending)
    } else if let Some(mark) = input.sample {
        value = valuation(
            input.open,
            input.position,
            mark,
            lane.funding.ok_or(Error::InvalidScreen)?,
        )?;
        if value.is_none() {
            Some(ScreenArchiveFinanceUnknown::InvalidValuationProxy)
        } else {
            None
        }
    } else {
        Some(ScreenArchiveFinanceUnknown::MarkUnknown)
    };
    lane.unknown_seen |= unknown.is_some();
    let equity = value.as_ref().map(|v| v.equity);
    lane.daily.roll(
        input.day_start,
        input.effective,
        input.position.first_fill_effective_ms,
        input.initial,
        equity,
    );
    lane.weekly.roll(
        input.week_start,
        input.effective,
        input.position.first_fill_effective_ms,
        input.initial,
        equity,
    );
    let daily = lane.daily.report(equity, Decimal::new(1, 2))?;
    let weekly = lane.weekly.report(equity, Decimal::new(2, 2))?;
    let peak_before = lane.peak;
    let dd = limit_status(Some(peak_before), equity, Decimal::new(5, 2))?;
    lane.drawdown_latched |= breach(dd);
    if let Some(e) = equity {
        lane.peak.minimum = lane.peak.minimum.max(e.minimum);
        lane.peak.maximum = lane.peak.maximum.max(e.maximum);
    }
    Ok(ScreenArchiveFinancialVariant {
        valuation: value,
        unknown,
        funding_accumulated: lane.funding,
        daily,
        weekly,
        drawdown: ScreenArchiveFinancialLimit {
            baseline: Some(peak_before),
            baseline_effective_ms: None,
            threshold_fraction: Decimal::new(5, 2),
            status: dd,
            latched: lane.drawdown_latched,
        },
        sampled_peak: lane.peak,
        unknown_valuation_seen: lane.unknown_seen,
        action: None,
        first_trigger: input.prior,
    })
}

impl ArchiveFinancialState {
    pub(super) fn new(
        open: &ScreenArchivePositionResolution,
        scenario: &ScreenArchiveFinancialScenario,
    ) -> Result<Self, Error> {
        let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
        let at = position.first_fill_effective_ms;
        let initial = ScreenArchiveMoneyRange::point(open.account.initial_balance);
        let day = at / DAY * DAY;
        let week = week_start(scenario.week_anchor_ms, at)?;
        Ok(Self {
            f1: Lane::new(initial, day, week),
            f2: Lane::new(initial, day, week),
        })
    }

    pub(super) fn observe(
        &mut self,
        input: FinancialInput<'_, '_>,
    ) -> Result<ScreenArchiveFinancialReport, Error> {
        let header = input.archive.header();
        let scenario = header
            .financial_scenario
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let exit_scenario = header.exit_scenario.as_ref().ok_or(Error::InvalidScreen)?;
        let position = input.open.position.as_ref().ok_or(Error::InvalidScreen)?;
        let effective = input.row.row.expected_end_ms;
        let as_of = input.row.row.decision_at_ms;
        let day_start = effective / DAY * DAY;
        let week_start = week_start(scenario.week_anchor_ms, effective)?;
        for r in input.funding {
            self.f1.credit(&r.f1)?;
            self.f2.credit(&r.f2)?;
        }
        if !input.unexpected.is_empty() {
            self.f1.funding = None;
            self.f2.funding = None;
        }
        let pending_funding = input
            .next_funding_settlement_ms
            .is_some_and(|s| s.saturating_sub(FUZZ_MS) <= effective);
        let (prior_f1, prior_f2) = input.mark.trigger_windows();
        let f2_available = input
            .open
            .entry
            .entry
            .entry
            .as_ref()
            .ok_or(Error::InvalidScreen)?
            .f2_profit
            .is_some();
        let sample = if prior_f1.is_none() || (f2_available && prior_f2.is_none()) {
            mark_sample(&input)?
        } else {
            None
        };
        let initial = ScreenArchiveMoneyRange::point(input.open.account.initial_balance);
        let mut f1 = observe_lane(
            &mut self.f1,
            LaneInput {
                open: input.open,
                position,
                sample: sample.as_ref(),
                effective,
                day_start,
                week_start,
                initial,
                pending_funding,
                prior: prior_f1,
                available: true,
            },
        )?;
        let mut f2 = observe_lane(
            &mut self.f2,
            LaneInput {
                open: input.open,
                position,
                sample: sample.as_ref(),
                effective,
                day_start,
                week_start,
                initial,
                pending_funding,
                prior: prior_f2,
                available: f2_available,
            },
        )?;
        for f in [&mut f1, &mut f2] {
            if f.valuation.is_some()
                && (breach(f.daily.status) || breach(f.weekly.status) || breach(f.drawdown.status))
            {
                let action = exit::financial_action(input.open, input.row, exit_scenario)?;
                f.first_trigger = Some(action.window);
                f.action = Some(action);
            }
        }
        input.mark.record_timed_exit(
            f1.action.as_ref().map(|a| a.window),
            f2.action.as_ref().map(|a| a.window),
        )?;
        Ok(ScreenArchiveFinancialReport {
            model_version: "F1-F2-screen-archive-financial-sampled-assumed-v1",
            scenario: scenario.clone(),
            effective_at_ms: effective,
            model_as_of_ms: as_of,
            day_start_ms: day_start,
            week_start_ms: week_start,
            initial_balance: input.open.account.initial_balance,
            f1,
            f2,
            conditional_on_survival: true,
            assumption: "hourly_sampled_mark_close_proxy_conditional_funding_range_not_executable_equity_or_complete_path_peak",
            money_applied: false,
            risk_path_verified: false,
            confirmation_eligible: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_boundary_and_interval_breaches_are_not_optimistic() {
        let baseline = Some(ScreenArchiveMoneyRange::point(Decimal::from(100)));
        for (limit, edge) in [
            (Decimal::new(1, 2), 99),
            (Decimal::new(2, 2), 98),
            (Decimal::new(5, 2), 95),
        ] {
            let at = Some(ScreenArchiveMoneyRange::point(Decimal::from(edge)));
            assert_eq!(
                limit_status(baseline, at, limit).unwrap(),
                ScreenArchiveFinancialLimitStatus::AllOutcomesBreach
            );
            let above = Some(ScreenArchiveMoneyRange::point(
                Decimal::from(edge) + Decimal::new(1, 3),
            ));
            assert_eq!(
                limit_status(baseline, above, limit).unwrap(),
                ScreenArchiveFinancialLimitStatus::Below
            );
            let mixed = Some(ScreenArchiveMoneyRange {
                minimum: Decimal::from(edge) - Decimal::new(1, 3),
                maximum: Decimal::from(edge) + Decimal::new(1, 3),
            });
            assert_eq!(
                limit_status(baseline, mixed, limit).unwrap(),
                ScreenArchiveFinancialLimitStatus::PossibleBreach
            );
            assert_eq!(
                limit_status(baseline, None, limit).unwrap(),
                ScreenArchiveFinancialLimitStatus::Unknown
            );
        }
        let mixed_baseline = Some(ScreenArchiveMoneyRange {
            minimum: Decimal::new(-1, 0),
            maximum: Decimal::from(100),
        });
        assert_eq!(
            limit_status(
                mixed_baseline,
                Some(ScreenArchiveMoneyRange::point(Decimal::from(100))),
                Decimal::new(1, 2)
            )
            .unwrap(),
            ScreenArchiveFinancialLimitStatus::PossibleBreach
        );
    }

    #[test]
    fn period_does_not_invent_baseline_after_boundary_or_clear_latch_without_reconciliation() {
        let initial = ScreenArchiveMoneyRange::point(Decimal::from(100));
        let mut p = Period::new(DAY, initial);
        assert!(
            p.report(
                Some(ScreenArchiveMoneyRange::point(Decimal::from(99))),
                Decimal::new(1, 2)
            )
            .unwrap()
            .latched
        );
        p.roll(2 * DAY, 2 * DAY, DAY + 100, initial, None);
        p.roll(
            2 * DAY,
            2 * DAY + 3_600_000,
            DAY + 100,
            initial,
            Some(initial),
        );
        let v = p.report(Some(initial), Decimal::new(1, 2)).unwrap();
        assert_eq!(v.status, ScreenArchiveFinancialLimitStatus::Unknown);
        assert!(v.baseline.is_none());
        assert!(v.latched);
        p.roll(3 * DAY, 3 * DAY, DAY + 100, initial, Some(initial));
        let v = p.report(Some(initial), Decimal::new(1, 2)).unwrap();
        assert_eq!(v.baseline, Some(initial));
        assert_eq!(v.status, ScreenArchiveFinancialLimitStatus::Below);
        assert!(v.latched);
    }
}
