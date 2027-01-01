use super::screen::{ScreenBarEvidence, ScreenCosts, ScreenUnknown, costs_at, receipt};
use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind},
        dataset::DatasetAvailability,
        ledger::PositionSide,
        protection::{stop_crossed, stop_level},
        trend::{TrendDisposition, TrendExposure, TrendInput, TrendReport, TrendState},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

const HOUR_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenLatency {
    Ms250,
    Ms750,
    Ms2000,
}

#[derive(Clone, Copy)]
pub struct ScreenCandidateInput<'a> {
    pub expected_start_ms: u64,
    pub decision_at_ms: u64,
    pub contract: Option<&'a Candle>,
    pub mark: Option<&'a Candle>,
    pub costs: Option<&'a ScreenCosts>,
    pub exposure: TrendExposure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "reason", content = "trend", rename_all = "snake_case")]
pub enum ScreenCandidateSkip {
    ContractUnknown,
    Trend(TrendDisposition),
    LatencyExpired,
    MarkUnknown,
    MissingCosts,
    InvalidStop,
    StopCrossed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenCandidatePlan {
    pub side: PositionSide,
    pub reference_proxy: Decimal,
    pub reference_assumption: &'static str,
    pub average_true_range: Decimal,
    pub stop: Decimal,
    pub signal_effective_ms: u64,
    pub signal_available_ms: u64,
    pub decision_at_ms: u64,
    pub earliest_scenario_fill_ms: u64,
    pub entry_deadline_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenCandidateReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub availability: DatasetAvailability,
    pub latency: ScreenLatency,
    pub expected_start_ms: u64,
    pub expected_end_ms: u64,
    pub decision_at_ms: u64,
    pub exposure: TrendExposure,
    pub contract: Option<ScreenBarEvidence>,
    pub contract_unknown: Option<ScreenUnknown>,
    pub mark: Option<ScreenBarEvidence>,
    pub mark_unknown: Option<ScreenUnknown>,
    pub trend: Option<TrendReport>,
    pub costs: Option<ScreenCosts>,
    pub candidate: Option<ScreenCandidatePlan>,
    pub skip: Option<ScreenCandidateSkip>,
    pub execution_verified: bool,
}

pub(crate) struct CandidateState {
    symbol: String,
    availability: DatasetAvailability,
    latency: ScreenLatency,
    trend: TrendState,
    next_start_ms: u64,
    last_decision_ms: u64,
}

fn observed_bar(
    bar: Option<&Candle>,
    kind: CandleKind,
    start_ms: u64,
    end_ms: u64,
    as_of_ms: u64,
) -> Result<(Option<ScreenBarEvidence>, Option<ScreenUnknown>), Error> {
    let Some(bar) = bar else {
        return Ok((None, Some(ScreenUnknown::MissingBar)));
    };
    if bar.available_at_ms > as_of_ms {
        return Ok((None, Some(ScreenUnknown::BarUnavailable)));
    }
    if bar.start_ms != start_ms {
        return Ok((None, Some(ScreenUnknown::Gap)));
    }
    if bar.effective_at_ms != end_ms
        || bar.available_at_ms < end_ms
        || !bar.values.valid(kind)
        || !receipt(&bar.receipt)
    {
        return Err(Error::InvalidScreen);
    }
    Ok((
        Some(ScreenBarEvidence {
            start_ms: bar.start_ms,
            effective_at_ms: bar.effective_at_ms,
            available_at_ms: bar.available_at_ms,
            receipt: bar.receipt.clone(),
            open: bar.values.open,
            high: bar.values.high,
            low: bar.values.low,
            close: bar.values.close,
        }),
        None,
    ))
}

fn candidate_plan(report: &mut ScreenCandidateReport) -> Result<(), Error> {
    let Some(trend) = &report.trend else {
        report.skip = Some(ScreenCandidateSkip::ContractUnknown);
        return Ok(());
    };
    let Some(side) = trend.candidate else {
        report.skip = Some(ScreenCandidateSkip::Trend(trend.disposition));
        return Ok(());
    };
    let latency_ms = match report.latency {
        ScreenLatency::Ms250 => 250,
        ScreenLatency::Ms750 => 750,
        ScreenLatency::Ms2000 => 2_000,
    };
    let earliest_scenario_fill_ms = report
        .decision_at_ms
        .checked_add(latency_ms)
        .ok_or(Error::Arithmetic)?;
    if earliest_scenario_fill_ms >= trend.entry_deadline_ms {
        report.skip = Some(ScreenCandidateSkip::LatencyExpired);
        return Ok(());
    }
    let Some(mark) = &report.mark else {
        report.skip = Some(ScreenCandidateSkip::MarkUnknown);
        return Ok(());
    };
    let Some(costs) = &report.costs else {
        report.skip = Some(ScreenCandidateSkip::MissingCosts);
        return Ok(());
    };
    let a = trend.average_true_range.ok_or(Error::InvalidScreen)?;
    let reference = trend.close_price;
    let Some(stop) = stop_level(reference, a, costs.tick_size, side)? else {
        report.skip = Some(ScreenCandidateSkip::InvalidStop);
        return Ok(());
    };
    if stop_crossed(side, mark.close, stop) {
        report.skip = Some(ScreenCandidateSkip::StopCrossed);
        return Ok(());
    }
    report.candidate = Some(ScreenCandidatePlan {
        side,
        reference_proxy: reference,
        reference_assumption: "known_contract_close_reference_not_fill",
        average_true_range: a,
        stop,
        signal_effective_ms: trend.effective_at_ms,
        signal_available_ms: trend.available_at_ms,
        decision_at_ms: trend.decision_at_ms,
        earliest_scenario_fill_ms,
        entry_deadline_ms: trend.entry_deadline_ms,
    });
    Ok(())
}

impl CandidateState {
    pub(crate) fn new(
        symbol: &str,
        availability: DatasetAvailability,
        start_ms: u64,
        latency: ScreenLatency,
    ) -> Result<Self, Error> {
        if start_ms == 0 || !start_ms.is_multiple_of(HOUR_MS) {
            return Err(Error::InvalidScreen);
        }
        Ok(Self {
            symbol: symbol.to_owned(),
            availability,
            latency,
            trend: TrendState::new(symbol, availability)?,
            next_start_ms: start_ms,
            last_decision_ms: 0,
        })
    }

    pub(crate) fn observe(
        &mut self,
        input: ScreenCandidateInput<'_>,
    ) -> Result<ScreenCandidateReport, Error> {
        let start = input.expected_start_ms;
        let end = start.checked_add(HOUR_MS).ok_or(Error::Arithmetic)?;
        if start != self.next_start_ms
            || input.decision_at_ms < end
            || input.decision_at_ms < self.last_decision_ms
        {
            return Err(Error::InvalidScreen);
        }
        let (contract, contract_unknown) = observed_bar(
            input.contract,
            CandleKind::Contract,
            start,
            end,
            input.decision_at_ms,
        )?;
        let (mark, mark_unknown) = observed_bar(
            input.mark,
            CandleKind::Mark,
            start,
            end,
            input.decision_at_ms,
        )?;
        let costs = costs_at(input.costs, input.decision_at_ms)?;
        let trend = if contract.is_some() {
            Some(self.trend.observe(TrendInput {
                symbol: &self.symbol,
                kind: CandleKind::Contract,
                interval: CandleInterval::Hour,
                finalized: true,
                candle: input.contract.ok_or(Error::InvalidScreen)?,
                decision_at_ms: input.decision_at_ms,
                exposure: input.exposure,
            })?)
        } else {
            None
        };
        let mut report = ScreenCandidateReport {
            model_version: "F1-screen-candidate-v1",
            symbol: self.symbol.clone(),
            availability: self.availability,
            latency: self.latency,
            expected_start_ms: start,
            expected_end_ms: end,
            decision_at_ms: input.decision_at_ms,
            exposure: input.exposure,
            contract,
            contract_unknown,
            mark,
            mark_unknown,
            trend,
            costs,
            candidate: None,
            skip: None,
            execution_verified: false,
        };
        candidate_plan(&mut report)?;
        self.next_start_ms = end;
        self.last_decision_ms = input.decision_at_ms;
        Ok(report)
    }
}
