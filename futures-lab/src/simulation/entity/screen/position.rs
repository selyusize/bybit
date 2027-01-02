use super::{
    ScreenArchiveEntryReport, ScreenArchiveExitReport, ScreenArchiveExitScenario,
    ScreenArchiveFinancialReport, ScreenArchiveFinancialScenario, ScreenArchiveFundingClock,
    ScreenArchiveFundingReport, ScreenArchiveHeader, ScreenArchiveInput, ScreenArchiveMinuteClock,
    ScreenArchiveOutcomeReport, ScreenArchiveReport, ScreenArchiveRequest,
    ScreenArchiveUnexpectedFunding, ScreenCosts, ScreenEntryInput, ScreenEntryOutcome,
    ScreenEntryPriceModel, ScreenEntryScenario, ScreenOpenPosition, ScreenSizingCandidate,
    ScreenSizingCapital, ScreenSizingDisposition, ScreenSizingReport, ScreenSizingRequest,
    archive::ArchiveState,
    entry::EntryResolution,
    exit,
    finance::{ArchiveFinancialState, FinancialInput},
    funding::ArchiveFundingState,
    mark::{ArchiveMarkState, MarkSlice, ScreenArchiveMarkReport, hourly_candle},
    outcome::ArchiveOutcomeState,
    screen::receipt,
    size,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::CandleInterval,
        dataset::VerifiedDataset,
        decimal_grid::multiply,
        market_snapshot::InstrumentSpec,
        trading_terms::{TermVersion, TradingTerms},
        trend::TrendExposure,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

const DAY_MS: u64 = 86_400_000;
const CAPITAL_ASSUMPTION: &str =
    "registered_usdt_scenario_flat_before_start_no_cash_flows_until_first_conditional_open";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveAccountScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub initial_balance: Decimal,
}

#[derive(Clone, Copy)]
pub struct ScreenArchivePositionInput<'a> {
    pub expected_start_ms: u64,
    pub costs: Option<&'a ScreenCosts>,
    pub spec: Option<&'a TermVersion<InstrumentSpec>>,
    pub terms: &'a TradingTerms,
}

#[derive(Debug, Serialize)]
pub struct ScreenArchivePositionObservation {
    pub account: ScreenArchiveAccountScenario,
    pub capital_assumption: &'static str,
    pub model_version: &'static str,
    pub candidate: ScreenArchiveReport,
    pub sizing: Option<ScreenSizingReport>,
    pub mark_path: Option<ScreenArchiveMarkReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minute_clock: Option<ScreenArchiveMinuteClock>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub minute_mark_paths: Vec<ScreenArchiveMarkReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub funding_clock: Option<ScreenArchiveFundingClock>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub funding: Vec<ScreenArchiveFundingReport>,
    pub next_funding_settlement_ms: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unexpected_funding: Vec<ScreenArchiveUnexpectedFunding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<ScreenArchiveExitReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub financial: Option<ScreenArchiveFinancialReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ScreenArchiveOutcomeReport>,
    pub pending: bool,
    pub position_unresolved: bool,
    pub confirmation_eligible: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScreenArchivePositionResolution {
    pub account: ScreenArchiveAccountScenario,
    pub capital_assumption: &'static str,
    pub model_version: &'static str,
    pub entry: ScreenArchiveEntryReport,
    pub sizing: ScreenSizingReport,
    pub position: Option<ScreenOpenPosition>,
    pub confirmation_eligible: bool,
}

pub(crate) struct ArchivePositionState<'a> {
    archive: ArchiveState<'a>,
    account: ScreenArchiveAccountScenario,
    resolution: EntryResolution,
    pending: Option<ScreenSizingReport>,
    open: Option<ScreenArchivePositionResolution>,
    mark: Option<ArchiveMarkState>,
    funding: Option<ArchiveFundingState>,
    financial: Option<ArchiveFinancialState>,
    outcome: ArchiveOutcomeState,
}

pub(super) fn flat_capital(
    account: &ScreenArchiveAccountScenario,
    decision: u64,
) -> ScreenSizingCapital {
    let day_start = decision / DAY_MS * DAY_MS;
    ScreenSizingCapital {
        source_ref: account.source_ref.clone(),
        effective_at_ms: decision,
        available_at_ms: decision,
        day_start_ms: day_start,
        day_start_available_ms: day_start,
        conservative_equity: account.initial_balance,
        day_start_equity: account.initial_balance,
        free_balance: account.initial_balance,
    }
}

pub(super) fn open_geometry(
    size: &ScreenSizingReport,
    entry: &super::ScreenEntryReport,
) -> Result<ScreenOpenPosition, Error> {
    let plan = size
        .candidate
        .candidate
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    let costs = size.candidate.costs.as_ref().ok_or(Error::InvalidScreen)?;
    let prices = size.prices.as_ref().ok_or(Error::InvalidScreen)?;
    let lot = size.selected.as_ref().ok_or(Error::InvalidScreen)?;
    let fill = entry.entry.as_ref().ok_or(Error::InvalidScreen)?;
    if entry.candidate != size.candidate
        || entry.scenario != size.scenario
        || size.disposition != ScreenSizingDisposition::ConditionalQuantity
        || !lot.reasons.is_empty()
        || lot.quantity <= Decimal::ZERO
        || fill.side != plan.side
        || fill.point.is_some()
        || fill.source_price != prices.reference
        || fill.price_proxy != prices.entry_proxy
        || fill.limit_price != prices.entry_limit
        || fill.stop != prices.stop
        || fill.stop != plan.stop
        || fill.modeled_effective_ms != plan.earliest_scenario_fill_ms
        || fill.model_available_ms != entry.as_of_ms
        || fill.open_fee_per_base != multiply(fill.price_proxy, costs.open_fee_rate)?
        || lot.entry_notional != multiply(fill.price_proxy, lot.quantity)?
        || lot.open_fee != size::fee(lot.entry_notional, costs.open_fee_rate)?
    {
        return Err(Error::InvalidScreen);
    }
    Ok(ScreenOpenPosition {
        side: fill.side,
        quantity: lot.quantity,
        entry_price: fill.price_proxy,
        signal_effective_ms: plan.signal_effective_ms,
        signal_available_ms: plan.signal_available_ms,
        entry_decision_ms: plan.decision_at_ms,
        first_fill_effective_ms: fill.modeled_effective_ms,
        first_fill_available_ms: fill.model_available_ms,
        stop: fill.stop,
        profit: None,
    })
}

impl<'a> ArchivePositionState<'a> {
    pub(crate) fn new(
        dataset: &'a VerifiedDataset,
        request: ScreenArchiveRequest,
        scenario: ScreenEntryScenario,
        account: ScreenArchiveAccountScenario,
        minute_clock: Option<ScreenArchiveMinuteClock>,
        funding_clock: Option<ScreenArchiveFundingClock>,
        exit_scenario: Option<ScreenArchiveExitScenario>,
    ) -> Result<Self, Error> {
        if scenario.price_model != ScreenEntryPriceModel::ReferenceProxy
            || !receipt(&account.source_ref)
            || account.registered_at_ms == 0
            || account.registered_at_ms > request.run_as_of_ms
            || account.initial_balance <= Decimal::ZERO
        {
            return Err(Error::InvalidScreen);
        }
        let resolution = EntryResolution::new(scenario.clone(), request.run_as_of_ms)?;
        let mut archive = ArchiveState::new(dataset, request)?;
        archive.register_entry_scenario(scenario);
        if let Some(clock) = minute_clock {
            archive.register_minute_clock(dataset, clock)?;
        }
        if let Some(clock) = funding_clock {
            archive.register_funding_clock(dataset, clock)?;
        }
        if let Some(scenario) = exit_scenario {
            archive.register_exit_scenario(scenario)?;
        }
        Ok(Self {
            archive,
            account,
            resolution,
            pending: None,
            open: None,
            mark: None,
            funding: None,
            financial: None,
            outcome: ArchiveOutcomeState::default(),
        })
    }

    pub(crate) fn with_financial_scenario(
        mut self,
        scenario: ScreenArchiveFinancialScenario,
    ) -> Result<Self, Error> {
        self.archive.register_financial_scenario(scenario)?;
        Ok(self)
    }

    pub(crate) fn header(&self) -> &ScreenArchiveHeader {
        self.archive.header()
    }

    pub(crate) fn account(&self) -> &ScreenArchiveAccountScenario {
        &self.account
    }

    pub(crate) fn open_position(&self) -> Option<&ScreenArchivePositionResolution> {
        self.open.as_ref()
    }

    pub(crate) fn observe(
        &mut self,
        input: ScreenArchivePositionInput<'_>,
    ) -> Result<ScreenArchivePositionObservation, Error> {
        if self.pending.is_some() {
            return Err(Error::InvalidScreen);
        }
        let exposure = if self.open.is_some() {
            TrendExposure::Unknown
        } else {
            TrendExposure::Flat
        };
        let candidate = self.archive.observe(ScreenArchiveInput {
            expected_start_ms: input.expected_start_ms,
            costs: input.costs,
            exposure,
        })?;
        self.resolution.check_next(candidate.row.decision_at_ms)?;
        let sizing = if candidate.row.candidate.is_some() {
            if self.open.is_some() {
                return Err(Error::InvalidScreen);
            }
            let capital = flat_capital(&self.account, candidate.row.decision_at_ms);
            let report = size::evaluate(ScreenSizingRequest {
                candidate: ScreenSizingCandidate::Archive {
                    header: self.archive.header(),
                    row: &candidate,
                },
                spec: input.spec,
                terms: input.terms,
                capital: Some(&capital),
            })?;
            if report.disposition == ScreenSizingDisposition::ConditionalQuantity {
                self.resolution.accept(&candidate.row)?;
                self.pending = Some(report.clone());
            }
            Some(report)
        } else {
            None
        };
        let minute_clock = self.archive.header().minute_clock.clone();
        let mut minute_mark_paths = Vec::new();
        let mark_path = match (&self.open, &mut self.mark) {
            (Some(open), Some(mark)) if minute_clock.is_some() => {
                for start in
                    (candidate.row.expected_start_ms..candidate.row.expected_end_ms).step_by(60_000)
                {
                    let (as_of_ms, p) = self
                        .archive
                        .minute_projection(start, candidate.row.decision_at_ms)?;
                    minute_mark_paths.push(mark.observe(
                        open,
                        &MarkSlice {
                            symbol: &candidate.row.symbol,
                            interval: CandleInterval::Minute,
                            start,
                            end: start.checked_add(60_000).ok_or(Error::Arithmetic)?,
                            as_of_ms,
                            source: p.source.as_ref(),
                            unknown: p.unknown,
                            candle: p.candle.as_ref(),
                        },
                    )?);
                }
                None
            }
            (Some(open), Some(mark)) => {
                let candle = candidate
                    .row
                    .mark
                    .as_ref()
                    .map(|_| hourly_candle(&candidate))
                    .transpose()?;
                Some(mark.observe(
                    open,
                    &MarkSlice {
                        symbol: &candidate.row.symbol,
                        interval: CandleInterval::Hour,
                        start: candidate.row.expected_start_ms,
                        end: candidate.row.expected_end_ms,
                        as_of_ms: candidate.row.decision_at_ms,
                        source: candidate.mark_source.as_ref(),
                        unknown: candidate.mark_unknown,
                        candle: candle.as_ref(),
                    },
                )?)
            }
            (None, None) => None,
            _ => return Err(Error::InvalidScreen),
        };
        let mut exit = match (
            &self.open,
            &mut self.mark,
            &self.archive.header().exit_scenario,
        ) {
            (Some(open), Some(mark), Some(scenario))
                if self.financial.is_none()
                    || exit::holding_due(open, candidate.row.decision_at_ms)? =>
            {
                Some(exit::evaluate(
                    open,
                    &candidate,
                    mark,
                    scenario,
                    &self.archive,
                )?)
            }
            _ => None,
        };
        let funding_clock = self.archive.header().funding_clock.clone();
        let (funding, next_funding_settlement_ms, unexpected_funding) =
            match (&self.open, &self.mark, &mut self.funding) {
                (Some(open), Some(mark), Some(funding)) => {
                    let reports = funding.observe(
                        &self.archive,
                        open,
                        mark,
                        candidate.row.expected_end_ms,
                        candidate.row.decision_at_ms,
                    )?;
                    let unexpected = funding.unexpected(
                        &self.archive,
                        open,
                        candidate.row.expected_end_ms,
                        candidate.row.decision_at_ms,
                    )?;
                    (reports, funding.next_settlement(open), unexpected)
                }
                (_, _, None) => (Vec::new(), None, Vec::new()),
                _ => return Err(Error::InvalidScreen),
            };
        let financial = match (&self.open, &mut self.mark, &mut self.financial) {
            (Some(open), Some(mark), Some(financial)) => {
                Some(financial.observe(FinancialInput {
                    archive: &self.archive,
                    open,
                    row: &candidate,
                    mark,
                    funding: &funding,
                    next_funding_settlement_ms,
                    unexpected: &unexpected_funding,
                })?)
            }
            (_, _, None) => None,
            _ => return Err(Error::InvalidScreen),
        };
        if exit.is_none()
            && let (Some(open), Some(mark), Some(scenario)) = (
                &self.open,
                &mut self.mark,
                &self.archive.header().exit_scenario,
            )
        {
            exit = Some(exit::evaluate(
                open,
                &candidate,
                mark,
                scenario,
                &self.archive,
            )?);
        }
        let mut observation = ScreenArchivePositionObservation {
            account: self.account.clone(),
            capital_assumption: CAPITAL_ASSUMPTION,
            model_version: "F1-screen-archive-position-candidate-assumed-v1",
            candidate,
            sizing,
            mark_path,
            minute_clock,
            minute_mark_paths,
            funding_clock,
            funding,
            next_funding_settlement_ms,
            unexpected_funding,
            exit,
            financial,
            outcome: None,
            pending: self.pending.is_some(),
            position_unresolved: self.open.is_some(),
            confirmation_eligible: false,
        };
        if let Some(open) = &self.open {
            observation.outcome = Some(self.outcome.observe(open, &observation)?);
        }
        Ok(observation)
    }

    pub(crate) fn resolve(
        &mut self,
        as_of_ms: u64,
    ) -> Result<ScreenArchivePositionResolution, Error> {
        if self.open.is_some() || as_of_ms > self.archive.header().request.run_as_of_ms {
            return Err(Error::InvalidScreen);
        }
        let sizing = self.pending.as_ref().ok_or(Error::InvalidScreen)?;
        let archive_candidate = sizing
            .archive_candidate
            .as_ref()
            .ok_or(Error::InvalidScreen)?
            .clone();
        let entry = self.resolution.resolve(ScreenEntryInput {
            as_of_ms,
            price: None,
        })?;
        let position = if entry.outcome == ScreenEntryOutcome::Conditional {
            Some(open_geometry(sizing, &entry)?)
        } else {
            None
        };
        let report = ScreenArchivePositionResolution {
            account: self.account.clone(),
            capital_assumption: CAPITAL_ASSUMPTION,
            model_version: "F1-screen-archive-position-assumed-v1",
            entry: ScreenArchiveEntryReport {
                model_version: "F1-screen-archive-entry-assumed-v1",
                archive_candidate,
                entry,
                confirmation_eligible: false,
            },
            sizing: sizing.clone(),
            position,
            confirmation_eligible: false,
        };
        if report.entry.entry.outcome != ScreenEntryOutcome::Pending {
            self.pending = None;
        }
        if let Some(position) = &report.position {
            self.mark = Some(ArchiveMarkState::new(
                position,
                if self.archive.header().minute_clock.is_some() {
                    CandleInterval::Minute
                } else {
                    CandleInterval::Hour
                },
            ));
            if self.archive.header().funding_clock.is_some() {
                self.funding = Some(ArchiveFundingState::new());
            }
            if let Some(scenario) = &self.archive.header().financial_scenario {
                self.financial = Some(ArchiveFinancialState::new(&report, scenario)?);
            }
            self.open = Some(report.clone());
        }
        Ok(report)
    }
}
