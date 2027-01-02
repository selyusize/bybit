use super::conversion::{FxFile, RubLaneValue, RubPoint, RubScenarioReport, RubWeek};
use super::expenses::{ExpenseBook, RubExhaustion};
use super::financial::{DrawdownState, EquityComponents, SampledDrawdown};
use super::period::{EquityRange, PeriodKind, TARGET, WeekLane, WeekStatus};
use super::statistics::WeeklyStatistics;
use crate::{
    Error,
    simulation::entity::{
        dataset::DatasetRef,
        screen::{ScreenArchiveAccountScenario, ScreenArchiveOutcomeLane},
        screen_run::{HOUR_MS, Scenario, ScreenJournalSeal},
    },
};
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::BTreeMap;

const WEEK_MS: u64 = 168 * HOUR_MS;
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct LaneEquity {
    pub equity: Option<EquityRange>,
    pub unknown: Option<String>,
    pub components: Option<EquityComponents>,
    pub conditional_outcome: Option<ScreenArchiveOutcomeLane>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EquitySource {
    RegisteredInitialBalance,
    AssumedFlat,
    ConditionalMarkValuation,
    ConditionalOpenAwaitingValuation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EquityPoint {
    pub effective_at_ms: u64,
    pub model_as_of_ms: u64,
    pub source: EquitySource,
    pub f1: LaneEquity,
    pub f2: LaneEquity,
}

impl EquityPoint {
    pub(crate) fn flat(
        effective_at_ms: u64,
        model_as_of_ms: u64,
        balance: Decimal,
        source: EquitySource,
    ) -> Self {
        let lane = LaneEquity {
            equity: Some(EquityRange::point(balance)),
            unknown: None,
            components: Some(EquityComponents::flat()),
            conditional_outcome: None,
        };
        Self {
            effective_at_ms,
            model_as_of_ms,
            source,
            f1: lane.clone(),
            f2: lane,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WeeklyRow {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub period: PeriodKind,
    pub opening: EquityPoint,
    pub closing: EquityPoint,
    pub observation_hours: u64,
    pub missing_market_hours: u64,
    pub uncertain_decisions: u64,
    pub f1_unknown_equity_hours: u64,
    pub f2_unknown_equity_hours: u64,
    pub reasons: BTreeMap<String, u64>,
    pub f1: WeekLane,
    pub f2: WeekLane,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    NotMetInScenario,
    MetInScenario,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct WeeklySummary {
    pub full_weeks: u64,
    pub at_or_above_target: u64,
    pub below_target: u64,
    pub negative: u64,
    pub unknown: u64,
    pub partial: u64,
    pub before_start_full_weeks: u64,
    pub target_status: TargetStatus,
    pub drawdown: SampledDrawdown,
    pub statistics: WeeklyStatistics,
}

#[derive(Debug, Serialize)]
pub struct ScreenWeeklyReport {
    pub model_version: &'static str,
    pub dataset: DatasetRef,
    pub symbol: String,
    pub week_anchor_ms: u64,
    pub range_start_ms: u64,
    pub range_end_exclusive_ms: u64,
    pub run_as_of_ms: u64,
    pub account: ScreenArchiveAccountScenario,
    pub journal: ScreenJournalSeal,
    pub weeks: Vec<WeeklyRow>,
    pub f1: WeeklySummary,
    pub f2: WeeklySummary,
    pub current_usdt: EquityPoint,
    pub current_rub: Option<EquityRange>,
    pub rub_unknown: &'static str,
    pub rub_scenario_sha256: Option<String>,
    pub rub_scenarios: Vec<RubScenarioReport>,
    pub target_fraction: Decimal,
    pub assumption: &'static str,
    pub screening_only: bool,
    pub confirmation_eligible: bool,
}

pub(crate) struct Observation {
    pub point: EquityPoint,
    pub missing_market: bool,
    pub uncertain_decision: bool,
    pub reasons: Vec<String>,
}

pub(crate) struct ReportState {
    dataset: DatasetRef,
    symbol: String,
    anchor: u64,
    start: u64,
    end: u64,
    cutoff: u64,
    account: ScreenArchiveAccountScenario,
    weeks: Vec<WeeklyRow>,
    opening: EquityPoint,
    current: EquityPoint,
    observed_through: u64,
    missing_market: u64,
    uncertain_decisions: u64,
    f1_unknown: u64,
    f2_unknown: u64,
    reasons: BTreeMap<String, u64>,
    f1_drawdown: DrawdownState,
    f2_drawdown: DrawdownState,
}

fn evaluate(
    start: &LaneEquity,
    end: &LaneEquity,
    period: PeriodKind,
    unknown: bool,
) -> Result<WeekLane, Error> {
    let fraction = match (start.equity, end.equity) {
        (Some(a), Some(b))
            if !unknown && a.minimum > Decimal::ZERO && b.minimum >= Decimal::ZERO =>
        {
            let minimum = b
                .minimum
                .checked_div(a.maximum)
                .and_then(|v| v.checked_sub(Decimal::ONE))
                .ok_or(Error::Arithmetic)?;
            let maximum = b
                .maximum
                .checked_div(a.minimum)
                .and_then(|v| v.checked_sub(Decimal::ONE))
                .ok_or(Error::Arithmetic)?;
            Some(EquityRange {
                minimum: minimum.normalize(),
                maximum: maximum.normalize(),
            })
        }
        _ => None,
    };
    let status = if period == PeriodKind::Partial {
        WeekStatus::Partial
    } else {
        match fraction {
            Some(r) if r.minimum >= TARGET => WeekStatus::AtOrAboveTarget,
            Some(r) if r.maximum < Decimal::ZERO => WeekStatus::Negative,
            Some(r) if r.minimum >= Decimal::ZERO && r.maximum < TARGET => WeekStatus::BelowTarget,
            _ => WeekStatus::Unknown,
        }
    };
    Ok(WeekLane {
        return_fraction: fraction,
        status,
    })
}

fn summarize<'a>(
    weeks: impl Iterator<Item = &'a WeekLane> + Clone,
    before: u64,
    drawdown: SampledDrawdown,
) -> WeeklySummary {
    let mut result = WeeklySummary {
        full_weeks: 0,
        at_or_above_target: 0,
        below_target: 0,
        negative: 0,
        unknown: 0,
        partial: 0,
        before_start_full_weeks: before,
        target_status: TargetStatus::Unknown,
        drawdown,
        statistics: WeeklyStatistics::from_weeks(weeks.clone()),
    };
    let mut failed = false;
    for week in weeks {
        match week.status {
            WeekStatus::Partial => {
                result.partial += 1;
                continue;
            }
            WeekStatus::AtOrAboveTarget => result.at_or_above_target += 1,
            WeekStatus::BelowTarget => result.below_target += 1,
            WeekStatus::Negative => result.negative += 1,
            WeekStatus::Unknown => result.unknown += 1,
        }
        result.full_weeks += 1;
        failed |= week.return_fraction.is_some_and(|r| r.maximum < TARGET);
    }
    result.target_status = if failed {
        TargetStatus::NotMetInScenario
    } else if result.full_weeks > 0 && result.full_weeks == result.at_or_above_target {
        TargetStatus::MetInScenario
    } else {
        TargetStatus::Unknown
    };
    result
}

impl ReportState {
    pub(crate) fn new(scenario: &Scenario) -> Result<Self, Error> {
        let start = scenario.request.start_ms;
        let end = scenario.request.end_exclusive_ms;
        let anchor = scenario.mode.financial_scenario.week_anchor_ms;
        let cutoff = scenario.request.run_as_of_ms;
        let initial = scenario.account.initial_balance;
        if anchor == 0
            || anchor > start
            || !anchor.is_multiple_of(HOUR_MS)
            || initial <= Decimal::ZERO
            || scenario.account.registered_at_ms > cutoff
            || scenario.mode.financial_scenario.registered_at_ms > cutoff
            || end <= start
            || (end - start) / WEEK_MS > 10_000
        {
            return Err(Error::ScreenJournalIntegrity);
        }
        let point = EquityPoint::flat(
            start,
            start,
            initial,
            EquitySource::RegisteredInitialBalance,
        );
        Ok(Self {
            dataset: scenario.dataset.clone(),
            symbol: scenario.request.symbol.clone(),
            anchor,
            start,
            end,
            cutoff,
            account: scenario.account.clone(),
            weeks: Vec::new(),
            opening: point.clone(),
            current: point,
            observed_through: start,
            missing_market: 0,
            uncertain_decisions: 0,
            f1_unknown: 0,
            f2_unknown: 0,
            reasons: BTreeMap::new(),
            f1_drawdown: DrawdownState::new(initial),
            f2_drawdown: DrawdownState::new(initial),
        })
    }

    pub(crate) fn observe(&mut self, observation: Observation) -> Result<(), Error> {
        let point = observation.point;
        let at = point.effective_at_ms;
        if at
            != self
                .observed_through
                .checked_add(HOUR_MS)
                .ok_or(Error::Arithmetic)?
            || at > self.end
            || point.model_as_of_ms < at
            || point.model_as_of_ms > self.cutoff
            || point.model_as_of_ms < self.current.model_as_of_ms
        {
            return Err(Error::ScreenJournalIntegrity);
        }
        self.observed_through = at;
        self.missing_market += u64::from(observation.missing_market);
        self.uncertain_decisions += u64::from(observation.uncertain_decision);
        self.f1_unknown += u64::from(point.f1.equity.is_none());
        self.f2_unknown += u64::from(point.f2.equity.is_none());
        for reason in observation.reasons {
            *self.reasons.entry(reason).or_default() += 1;
        }
        let uncertain = observation.missing_market || observation.uncertain_decision;
        self.f1_drawdown.observe(at, &point.f1, uncertain)?;
        self.f2_drawdown.observe(at, &point.f2, uncertain)?;
        self.current = point;
        if (at - self.anchor).is_multiple_of(WEEK_MS) || at == self.end {
            let start_ms = self.opening.effective_at_ms;
            let period =
                if (start_ms - self.anchor).is_multiple_of(WEEK_MS) && at - start_ms == WEEK_MS {
                    PeriodKind::Full
                } else {
                    PeriodKind::Partial
                };
            let missing = self.missing_market > 0 || self.uncertain_decisions > 0;
            let f1 = evaluate(
                &self.opening.f1,
                &self.current.f1,
                period,
                missing || self.f1_unknown > 0 || self.f1_drawdown.possibly_exhausted(),
            )?;
            let f2 = evaluate(
                &self.opening.f2,
                &self.current.f2,
                period,
                missing || self.f2_unknown > 0 || self.f2_drawdown.possibly_exhausted(),
            )?;
            self.weeks.push(WeeklyRow {
                start_ms,
                end_exclusive_ms: at,
                period,
                opening: self.opening.clone(),
                closing: self.current.clone(),
                observation_hours: (at - start_ms) / HOUR_MS,
                missing_market_hours: self.missing_market,
                uncertain_decisions: self.uncertain_decisions,
                f1_unknown_equity_hours: self.f1_unknown,
                f2_unknown_equity_hours: self.f2_unknown,
                reasons: std::mem::take(&mut self.reasons),
                f1,
                f2,
            });
            self.opening = self.current.clone();
            self.missing_market = 0;
            self.uncertain_decisions = 0;
            self.f1_unknown = 0;
            self.f2_unknown = 0;
        }
        Ok(())
    }

    pub(crate) fn resolution(&mut self, at: u64, opened: bool, unknown: bool) -> Result<(), Error> {
        if at <= self.current.model_as_of_ms || at > self.cutoff {
            return Err(Error::ScreenJournalIntegrity);
        }
        if opened {
            let lane = LaneEquity {
                equity: None,
                unknown: Some("awaiting_first_recorded_valuation".into()),
                components: None,
                conditional_outcome: None,
            };
            self.current = EquityPoint {
                effective_at_ms: at,
                model_as_of_ms: at,
                source: EquitySource::ConditionalOpenAwaitingValuation,
                f1: lane.clone(),
                f2: lane,
            };
        }
        if unknown {
            self.f1_drawdown.uncertain_resolution();
            self.f2_drawdown.uncertain_resolution();
            self.uncertain_decisions += 1;
            *self.reasons.entry("resolution_unknown".into()).or_default() += 1;
        }
        Ok(())
    }

    pub(crate) fn finish(self, journal: ScreenJournalSeal) -> Result<ScreenWeeklyReport, Error> {
        if self.observed_through != self.end {
            return Err(Error::ScreenJournalIntegrity);
        }
        let before = (self.start - self.anchor) / WEEK_MS;
        let f1 = summarize(
            self.weeks.iter().map(|w| &w.f1),
            before,
            self.f1_drawdown.finish(self.current.f1.equity.is_none()),
        );
        let f2 = summarize(
            self.weeks.iter().map(|w| &w.f2),
            before,
            self.f2_drawdown.finish(self.current.f2.equity.is_none()),
        );
        Ok(ScreenWeeklyReport {
            model_version: "screen-weekly-report-v1",
            dataset: self.dataset,
            symbol: self.symbol,
            week_anchor_ms: self.anchor,
            range_start_ms: self.start,
            range_end_exclusive_ms: self.end,
            run_as_of_ms: self.cutoff,
            account: self.account,
            journal,
            weeks: self.weeks,
            f1,
            f2,
            current_usdt: self.current,
            current_rub: None,
            rub_unknown: "no_registered_conversion_and_external_costs",
            rub_scenario_sha256: None,
            rub_scenarios: Vec::new(),
            target_fraction: TARGET,
            assumption: "registered_scenario_only_sampled_equity_conditional_on_survival_not_executable_no_repricing_or_new_trades",
            screening_only: true,
            confirmation_eligible: false,
        })
    }
}

impl ScreenWeeklyReport {
    pub(crate) fn apply_fx(&mut self, input: FxFile, sha256: String) -> Result<(), Error> {
        input.validate(
            &self.journal.prefix_sha256,
            self.range_start_ms,
            self.run_as_of_ms,
        )?;
        let mut reports = Vec::with_capacity(input.scenarios.len());
        for scenario in input.scenarios {
            let initial_outlay = scenario.outlay(self.account.initial_balance)?;
            let convert = |point: &EquityPoint| {
                if point.source == EquitySource::RegisteredInitialBalance {
                    RubPoint::initial(point.effective_at_ms, &initial_outlay)
                } else {
                    let mut converted = scenario.value(
                        point.effective_at_ms,
                        point.model_as_of_ms,
                        point.f1.equity,
                        point.f2.equity,
                    );
                    if self
                        .f1
                        .drawdown
                        .possible_exhaustion_at_ms
                        .is_some_and(|at| at <= point.effective_at_ms)
                    {
                        converted.f1 =
                            RubLaneValue::unavailable("possible_usdt_capital_exhaustion");
                    }
                    if self
                        .f2
                        .drawdown
                        .possible_exhaustion_at_ms
                        .is_some_and(|at| at <= point.effective_at_ms)
                    {
                        converted.f2 =
                            RubLaneValue::unavailable("possible_usdt_capital_exhaustion");
                    }
                    converted
                }
            };
            let expense_book = ExpenseBook::new(
                scenario.external_expenses.as_ref(),
                self.range_start_ms,
                self.run_as_of_ms,
            )?;
            let mut f1_exhaustion = RubExhaustion::default();
            let mut f2_exhaustion = RubExhaustion::default();
            let mut project = |point: &EquityPoint| {
                let mut converted = convert(point);
                converted.apply_expenses(
                    expense_book.at(point.effective_at_ms, point.model_as_of_ms),
                    &mut f1_exhaustion,
                    &mut f2_exhaustion,
                );
                converted
            };
            let mut weeks: Vec<RubWeek> = Vec::with_capacity(self.weeks.len());
            for week in &self.weeks {
                let opening = weeks
                    .last()
                    .map_or_else(|| project(&week.opening), |prior| prior.closing.clone());
                let closing = project(&week.closing);
                weeks.push(RubWeek {
                    start_ms: week.start_ms,
                    end_exclusive_ms: week.end_exclusive_ms,
                    period: week.period,
                    opening,
                    closing,
                });
            }
            let current = match weeks.last() {
                Some(week)
                    if week.closing.effective_at_ms == self.current_usdt.effective_at_ms
                        && week.closing.model_as_of_ms == self.current_usdt.model_as_of_ms =>
                {
                    week.closing.clone()
                }
                _ => project(&self.current_usdt),
            };
            let external_costs_included = current.expenses.cumulative_rub.is_some()
                && weeks.iter().all(|w| {
                    w.opening.expenses.cumulative_rub.is_some()
                        && w.closing.expenses.cumulative_rub.is_some()
                });
            reports.push(RubScenarioReport {
                declared_registered_no_later_than_start: scenario.registered_at_ms
                    <= self.range_start_ms,
                scenario,
                initial_outlay,
                weeks,
                current,
                external_costs_included,
                actual_external_costs_verified: false,
                f1_exhaustion,
                f2_exhaustion,
                tax_status: "before_tax",
                assumption: "hypothetical_fx_on_same_usdt_journal_no_resizing_no_actual_conversion",
                actual_fx_verified: false,
                confirmation_eligible: false,
            });
        }
        self.rub_scenario_sha256 = Some(sha256);
        self.rub_scenarios = reports;
        self.rub_unknown = "no_verified_actual_fx_and_external_costs";
        Ok(())
    }
}
