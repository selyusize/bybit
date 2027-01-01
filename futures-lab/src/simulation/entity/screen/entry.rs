use super::{
    ScreenCandidateInput, ScreenCandidatePlan, ScreenCandidateReport, ScreenLatency,
    candidate::CandidateState, screen::receipt,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::CandleKind,
        dataset::DatasetAvailability,
        decimal_grid::{multiply, units},
        ledger::PositionSide,
        lot_cost::{add, sub},
        protection::stop_crossed,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenEntryPriceModel {
    ReferenceProxy,
    TimedContractProxy,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenEntryScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub price_model: ScreenEntryPriceModel,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenEntryPricePoint {
    pub symbol: String,
    pub kind: CandleKind,
    pub price: Decimal,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub receipt: String,
}

#[derive(Clone, Copy)]
pub struct ScreenEntryInput<'a> {
    pub as_of_ms: u64,
    pub price: Option<&'a ScreenEntryPricePoint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenEntryOutcome {
    Pending,
    Unknown,
    Skipped,
    Conditional,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenEntryReason {
    AwaitingTime,
    PriceUnavailable,
    PriceTimeMismatch,
    DeadlineExpired,
    InvalidPrice,
    LimitExceeded,
    InvalidRiskGeometry,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenEntryAttempt {
    pub source_price: Decimal,
    pub point: Option<ScreenEntryPricePoint>,
    pub price_proxy: Decimal,
    pub limit_price: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenConditionalEntry {
    pub side: PositionSide,
    pub source_price: Decimal,
    pub point: Option<ScreenEntryPricePoint>,
    pub price_proxy: Decimal,
    pub limit_price: Decimal,
    pub modeled_effective_ms: u64,
    pub model_available_ms: u64,
    pub stop: Decimal,
    pub f2_profit: Option<Decimal>,
    pub open_fee_per_base: Decimal,
    pub unknown_mark_from_ms: u64,
    pub first_complete_minute_start_ms: u64,
    pub first_complete_hour_start_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenEntryReport {
    pub model_version: &'static str,
    pub scenario: ScreenEntryScenario,
    pub candidate: ScreenCandidateReport,
    pub as_of_ms: u64,
    pub outcome: ScreenEntryOutcome,
    pub reason: Option<ScreenEntryReason>,
    pub attempt: Option<ScreenEntryAttempt>,
    pub entry: Option<ScreenConditionalEntry>,
    pub execution_proxy: &'static str,
    pub execution_verified: bool,
    pub risk_verified: bool,
    pub funding_included: bool,
    pub mark_path_verified: bool,
}

pub(crate) struct EntryState {
    candidate: CandidateState,
    resolution: EntryResolution,
}

pub(super) struct EntryResolution {
    scenario: ScreenEntryScenario,
    pending: Option<ScreenCandidateReport>,
    last_time_ms: u64,
}

fn next_boundary(time_ms: u64, interval_ms: u64) -> Result<u64, Error> {
    let remainder = time_ms % interval_ms;
    if remainder == 0 {
        Ok(time_ms)
    } else {
        time_ms
            .checked_add(interval_ms - remainder)
            .ok_or(Error::Arithmetic)
    }
}

pub(super) fn entry_limit_price(
    reference: Decimal,
    tick_size: Decimal,
    buy: bool,
) -> Result<Decimal, Error> {
    let cap = Decimal::new(2, 3);
    let factor = if buy {
        add(Decimal::ONE, cap)?
    } else {
        sub(Decimal::ONE, cap)?
    };
    multiply(
        units(multiply(reference, factor)?, tick_size, !buy)?,
        tick_size,
    )
}

fn assess_price(
    input: ScreenEntryInput<'_>,
    candidate: &ScreenCandidatePlan,
    report: &mut ScreenEntryReport,
) -> Result<(), Error> {
    if input.as_of_ms >= candidate.entry_deadline_ms {
        report.outcome = ScreenEntryOutcome::Unknown;
        report.reason = Some(ScreenEntryReason::DeadlineExpired);
        return Ok(());
    }
    if input.as_of_ms < candidate.earliest_scenario_fill_ms {
        report.reason = Some(ScreenEntryReason::AwaitingTime);
        return Ok(());
    }
    let (source_price, point) = match report.scenario.price_model {
        ScreenEntryPriceModel::ReferenceProxy => (candidate.reference_proxy, None),
        ScreenEntryPriceModel::TimedContractProxy => {
            let Some(point) = input.price else {
                report.reason = Some(ScreenEntryReason::PriceUnavailable);
                return Ok(());
            };
            if point.available_at_ms > input.as_of_ms {
                report.reason = Some(ScreenEntryReason::PriceUnavailable);
                return Ok(());
            }
            if point.symbol != report.candidate.symbol
                || point.kind != CandleKind::Contract
                || point.price <= Decimal::ZERO
                || point.effective_at_ms == 0
                || point.available_at_ms < point.effective_at_ms
                || !receipt(&point.receipt)
            {
                return Err(Error::InvalidScreen);
            }
            if point.effective_at_ms != candidate.earliest_scenario_fill_ms {
                report.reason = Some(ScreenEntryReason::PriceTimeMismatch);
                return Ok(());
            }
            (point.price, Some(point.clone()))
        }
    };
    let costs = report
        .candidate
        .costs
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    let buy = candidate.side == PositionSide::Long;
    let price_proxy =
        super::screen::adverse_price(source_price, costs.adverse_fraction, costs.tick_size, buy)?;
    let limit_price = entry_limit_price(candidate.reference_proxy, costs.tick_size, buy)?;
    report.attempt = Some(ScreenEntryAttempt {
        source_price,
        point: point.clone(),
        price_proxy,
        limit_price,
    });
    report.outcome = ScreenEntryOutcome::Skipped;
    if price_proxy <= Decimal::ZERO || limit_price <= Decimal::ZERO {
        report.reason = Some(ScreenEntryReason::InvalidPrice);
        return Ok(());
    }
    if (buy && price_proxy > limit_price) || (!buy && price_proxy < limit_price) {
        report.reason = Some(ScreenEntryReason::LimitExceeded);
        return Ok(());
    }
    if stop_crossed(candidate.side, price_proxy, candidate.stop) {
        report.reason = Some(ScreenEntryReason::InvalidRiskGeometry);
        return Ok(());
    }
    let risk_distance = sub(price_proxy, candidate.stop)?.abs();
    let profit_distance = multiply(risk_distance, Decimal::TWO)?;
    let profit = if buy {
        add(price_proxy, profit_distance)?
    } else {
        sub(price_proxy, profit_distance)?
    };
    report.entry = Some(ScreenConditionalEntry {
        side: candidate.side,
        source_price,
        point,
        price_proxy,
        limit_price,
        modeled_effective_ms: candidate.earliest_scenario_fill_ms,
        model_available_ms: input.as_of_ms,
        stop: candidate.stop,
        f2_profit: (profit > Decimal::ZERO).then_some(profit),
        open_fee_per_base: multiply(price_proxy, costs.open_fee_rate)?,
        unknown_mark_from_ms: candidate.signal_effective_ms,
        first_complete_minute_start_ms: next_boundary(input.as_of_ms, 60_000)?,
        first_complete_hour_start_ms: next_boundary(input.as_of_ms, 3_600_000)?,
    });
    report.outcome = ScreenEntryOutcome::Conditional;
    report.reason = None;
    Ok(())
}

impl EntryState {
    pub(crate) fn new(
        symbol: &str,
        availability: DatasetAvailability,
        start_ms: u64,
        latency: ScreenLatency,
        scenario: ScreenEntryScenario,
    ) -> Result<Self, Error> {
        Ok(Self {
            candidate: CandidateState::new(symbol, availability, start_ms, latency)?,
            resolution: EntryResolution::new(scenario, start_ms)?,
        })
    }

    pub(crate) fn observe(
        &mut self,
        input: ScreenCandidateInput<'_>,
    ) -> Result<ScreenCandidateReport, Error> {
        self.resolution.check_next(input.decision_at_ms)?;
        let report = self.candidate.observe(input)?;
        self.resolution.accept(&report)?;
        Ok(report)
    }

    pub(crate) fn resolve(
        &mut self,
        input: ScreenEntryInput<'_>,
    ) -> Result<ScreenEntryReport, Error> {
        self.resolution.resolve(input)
    }
}

impl EntryResolution {
    pub(super) fn new(
        scenario: ScreenEntryScenario,
        registration_deadline_ms: u64,
    ) -> Result<Self, Error> {
        if scenario.registered_at_ms == 0
            || scenario.registered_at_ms > registration_deadline_ms
            || !receipt(&scenario.source_ref)
        {
            return Err(Error::InvalidScreen);
        }
        Ok(Self {
            scenario,
            pending: None,
            last_time_ms: 0,
        })
    }

    pub(super) fn check_next(&self, decision_at_ms: u64) -> Result<(), Error> {
        if self.pending.is_some() || decision_at_ms < self.last_time_ms {
            return Err(Error::InvalidScreen);
        }
        Ok(())
    }

    pub(super) fn accept(&mut self, report: &ScreenCandidateReport) -> Result<(), Error> {
        self.check_next(report.decision_at_ms)?;
        self.last_time_ms = report.decision_at_ms;
        if report.candidate.is_some() {
            self.pending = Some(report.clone());
        }
        Ok(())
    }

    pub(super) fn resolve(
        &mut self,
        input: ScreenEntryInput<'_>,
    ) -> Result<ScreenEntryReport, Error> {
        let row = self.pending.as_ref().ok_or(Error::InvalidScreen)?;
        if input.as_of_ms < self.last_time_ms {
            return Err(Error::InvalidScreen);
        }
        let candidate = row.candidate.as_ref().ok_or(Error::InvalidScreen)?;
        let mut report = ScreenEntryReport {
            model_version: if row.model_version == "F1-screen-candidate-assumed-v1" {
                "F1-screen-entry-proxy-assumed-v1"
            } else {
                "F1-screen-entry-proxy-v1"
            },
            scenario: self.scenario.clone(),
            candidate: row.clone(),
            as_of_ms: input.as_of_ms,
            outcome: ScreenEntryOutcome::Pending,
            reason: None,
            attempt: None,
            entry: None,
            execution_proxy: match self.scenario.price_model {
                ScreenEntryPriceModel::ReferenceProxy => {
                    "assumed_reference_at_delayed_time_no_book_or_price_observation"
                }
                ScreenEntryPriceModel::TimedContractProxy => {
                    "contract_price_point_at_delayed_time_no_book_or_fill_observation"
                }
            },
            execution_verified: false,
            risk_verified: false,
            funding_included: false,
            mark_path_verified: false,
        };
        assess_price(input, candidate, &mut report)?;
        self.last_time_ms = input.as_of_ms;
        if report.outcome != ScreenEntryOutcome::Pending {
            self.pending = None;
        }
        Ok(report)
    }
}
