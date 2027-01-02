use crate::{
    Error, Report,
    cli::action::goal::Action,
    infrastructure::goal_scenario_file::FileSource,
    simulation::{command::calculate_goal::Handler, query::read_goal_scenario::Fetcher},
};
use std::ffi::OsString;
use std::path::PathBuf;

pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<Report, Error> {
    let mut args = args.into_iter();
    match (args.next(), args.next(), args.next()) {
        (Some(mode), Some(path), None) if mode == "goal" => {
            let action = Action::new(Fetcher::new(Box::new(FileSource)), Handler);
            action.handle(PathBuf::from(path))
        }
        _ => Err(Error::Usage),
    }
}

pub async fn read_market(
    origin: &str,
    archive_dir: &std::path::Path,
    symbol: &str,
    max_age_ms: u64,
    clock: impl Fn() -> u64 + Send + Sync,
) -> Result<crate::MarketSnapshot, Error> {
    use crate::{
        infrastructure::bybit::PublicSource,
        simulation::command::accept_market::{Command, Handler},
    };
    let source = PublicSource::new(origin, archive_dir, clock)?;
    Handler::new(source)
        .handle(Command { symbol, max_age_ms })
        .await
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum CliReport {
    Goal(Report),
    Sizing(crate::SizingReport),
    Screen(crate::ScreenJournalSeal),
    Weekly(Box<crate::ScreenWeeklyReport>),
}

pub fn run_cli(args: impl IntoIterator<Item = OsString>) -> Result<CliReport, Error> {
    use crate::{
        cli::action::sizing,
        infrastructure::{screen_journal, screen_scenario_file, sizing_scenario_file},
        simulation::{
            command::{calculate_sizing, run_screen},
            query::{read_screen_scenario, read_sizing_scenario, read_weekly_report},
        },
    };
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [mode, path] if mode == "goal" => run([mode.clone(), path.clone()]).map(CliReport::Goal),
        [mode, path] if mode == "sizing" => {
            let action = sizing::Action::new(
                read_sizing_scenario::Fetcher::new(Box::new(sizing_scenario_file::FileSource)),
                calculate_sizing::Handler,
            );
            action.handle(PathBuf::from(path)).map(CliReport::Sizing)
        }
        [mode, root, path, output] if mode == "screen" => {
            let scenario =
                read_screen_scenario::Fetcher::new(Box::new(screen_scenario_file::FileSource))
                    .fetch(read_screen_scenario::Query {
                        path: PathBuf::from(path),
                    })?;
            let dataset = read_dataset(std::path::Path::new(root), &scenario.dataset)?;
            let journal = screen_journal::LocalJournal::new(std::path::Path::new(output))?;
            run_screen::Handler
                .handle(run_screen::Command {
                    dataset: &dataset,
                    scenario: &scenario,
                    journal,
                })
                .map(CliReport::Screen)
        }
        [mode, path] | [mode, path, _] if mode == "report" => {
            read_weekly_report::Fetcher::new(screen_journal::LocalReportSource)
                .fetch(read_weekly_report::Query {
                    path: std::path::Path::new(path),
                    fx_path: args.get(2).map(std::path::Path::new),
                })
                .map(|report| CliReport::Weekly(Box::new(report)))
        }
        [mode, path] if mode == "verify-screen" => {
            screen_journal::verify(std::path::Path::new(path)).map(CliReport::Screen)
        }
        _ => Err(Error::Usage),
    }
}

pub async fn read_history(
    origin: &str,
    archive_dir: &std::path::Path,
    request: crate::HistoryRequest<'_>,
    clock: impl Fn() -> u64 + Send + Sync,
) -> Result<crate::HistoryReport, Error> {
    use crate::{infrastructure::bybit::PublicSource, simulation::command::read_history::Handler};
    let source = PublicSource::new(origin, archive_dir, clock)?;
    Handler::new(source).handle(request).await
}

pub async fn read_funding_history(
    origin: &str,
    archive_dir: &std::path::Path,
    request: crate::FundingRequest<'_>,
    clock: impl Fn() -> u64 + Send + Sync,
) -> Result<crate::FundingHistory, Error> {
    use crate::{
        infrastructure::bybit::PublicSource, simulation::command::read_funding_history::Handler,
    };
    let source = PublicSource::new(origin, archive_dir, clock)?;
    Handler::new(source).handle(request).await
}

pub fn assess_history(
    request: crate::AssessmentRequest<'_>,
) -> Result<crate::HistoryAssessment, Error> {
    crate::simulation::command::assess_history::Handler.handle(request)
}

pub fn seal_dataset<I>(
    root: &std::path::Path,
    spec: crate::DatasetSpec,
    records: I,
) -> Result<crate::DatasetRef, Error>
where
    I: IntoIterator<Item = Result<crate::DatasetRecord, Error>>,
{
    use crate::{
        infrastructure::dataset::LocalStore,
        simulation::command::seal_dataset::{Command, Handler},
    };
    Handler::new(LocalStore::new(root)).handle(Command { spec, records })
}

pub fn verify_dataset(
    root: &std::path::Path,
    reference: &crate::DatasetRef,
) -> Result<crate::DatasetManifest, Error> {
    use crate::{
        infrastructure::dataset::LocalStore,
        simulation::query::verify_dataset::{Fetcher, Query},
    };
    Fetcher::new(LocalStore::new(root)).fetch(Query { reference })
}

pub fn read_dataset(
    root: &std::path::Path,
    reference: &crate::DatasetRef,
) -> Result<crate::VerifiedDataset, Error> {
    use crate::{
        infrastructure::dataset::LocalStore,
        simulation::query::read_dataset::{Fetcher, Query},
    };
    Fetcher::new(LocalStore::new(root)).fetch(Query { reference })
}

pub fn read_selection_fold(
    root: &std::path::Path,
    fold: &crate::SelectionFold,
    reference: &crate::DatasetRef,
) -> Result<crate::VerifiedDataset, Error> {
    fold.require_dataset(reference)?;
    read_dataset(root, reference)
}

pub fn read_selection_warmup(
    root: &std::path::Path,
    fold: &crate::SelectionFold,
    reference: &crate::DatasetRef,
    request: &crate::FoldWarmupRequest,
) -> Result<crate::FoldWarmup, Error> {
    fold.require_warmup_dataset(reference)?;
    let dataset = read_dataset(root, reference)?;
    crate::simulation::entity::screen::warmup(fold, &dataset, request)
}

pub fn replay_dataset(
    dataset: &crate::VerifiedDataset,
    checkpoint: Option<&crate::ReplayCheckpoint>,
    clock: impl Fn() -> u64,
) -> Result<crate::ReplayReport, Error> {
    use crate::{
        infrastructure::replay::{ControlledClock, DatasetSource},
        simulation::command::replay_dataset::{Command, Handler},
    };
    Handler::new(ControlledClock(clock), DatasetSource(dataset)).handle(Command { checkpoint })
}

pub struct LedgerSession {
    ledger: crate::simulation::entity::ledger::Ledger,
    journal: crate::infrastructure::ledger::LocalJournal,
    failed: bool,
}

impl LedgerSession {
    pub fn spec(&self) -> &crate::LedgerSpec {
        self.ledger.spec()
    }

    pub fn view(&self) -> &crate::LedgerView {
        self.ledger.view()
    }

    pub fn entries(&self) -> &[crate::LedgerEntry] {
        self.ledger.entries()
    }

    pub fn pin(&self) -> crate::LedgerPin {
        self.ledger.pin()
    }

    pub fn requires_recovery(&self) -> bool {
        self.failed
    }

    pub fn apply(&mut self, event: crate::LedgerEvent) -> Result<crate::LedgerOutcome, Error> {
        use crate::simulation::command::record_ledger::{Command, Handler};
        if self.failed {
            return Err(Error::LedgerStorage);
        }
        let result = Handler.handle(Command {
            ledger: &mut self.ledger,
            journal: &mut self.journal,
            event,
        });
        if matches!(result, Err(Error::LedgerStorage)) {
            self.failed = true;
        }
        result
    }
}

pub fn create_ledger(
    path: &std::path::Path,
    spec: crate::LedgerSpec,
) -> Result<LedgerSession, Error> {
    let ledger = crate::simulation::entity::ledger::Ledger::new(spec)?;
    let journal = crate::infrastructure::ledger::LocalJournal::create(path, &ledger)?;
    Ok(LedgerSession {
        ledger,
        journal,
        failed: false,
    })
}

pub fn open_ledger(
    path: &std::path::Path,
    expected_prefix: Option<&crate::LedgerPin>,
) -> Result<LedgerSession, Error> {
    let (journal, ledger) =
        crate::infrastructure::ledger::LocalJournal::open(path, expected_prefix)?;
    Ok(LedgerSession {
        ledger,
        journal,
        failed: false,
    })
}

pub fn assess_margin(request: crate::MarginRequest<'_>) -> Result<crate::MarginReport, Error> {
    use crate::simulation::command::assess_margin::{Command, Handler};
    Handler.handle(Command { request })
}

pub struct TrendSession {
    state: crate::simulation::entity::trend::TrendState,
    last_report: Option<crate::TrendReport>,
}

impl TrendSession {
    pub fn observe(&mut self, input: crate::TrendInput<'_>) -> Result<crate::TrendReport, Error> {
        use crate::simulation::command::observe_trend::{Command, Handler};
        let report = Handler.handle(Command {
            state: &mut self.state,
            input,
        })?;
        self.last_report = Some(report.clone());
        Ok(report)
    }
}

pub fn create_trend(
    symbol: &str,
    availability: crate::DatasetAvailability,
) -> Result<TrendSession, Error> {
    Ok(TrendSession {
        state: crate::simulation::entity::trend::TrendState::new(symbol, availability)?,
        last_report: None,
    })
}

pub struct ProtectionSession {
    state: crate::simulation::entity::protection::ProtectionState,
}

impl ProtectionSession {
    pub fn apply(
        &mut self,
        event: crate::ProtectionEvent<'_>,
    ) -> Result<crate::ProtectionReport, Error> {
        use crate::simulation::command::observe_protection::{Command, Handler};
        Handler.handle(Command {
            state: &mut self.state,
            event,
        })
    }
}

pub fn create_protection(
    symbol: &str,
    availability: crate::DatasetAvailability,
    tick: rust_decimal::Decimal,
    max_price_age_ms: u64,
) -> Result<ProtectionSession, Error> {
    Ok(ProtectionSession {
        state: crate::simulation::entity::protection::ProtectionState::new(
            symbol,
            availability,
            tick,
            max_price_age_ms,
        )?,
    })
}

pub fn assess_lot_cost(input: crate::LotCostRequest<'_>) -> Result<crate::LotCostReport, Error> {
    use crate::simulation::command::assess_lot_cost::{Command, Handler};
    Handler.handle(Command { input })
}

pub fn assess_f1_size(input: crate::F1SizingRequest<'_>) -> Result<crate::F1SizingReport, Error> {
    use crate::simulation::command::assess_f1_size::{Command, Handler};
    Handler.handle(Command { input })
}

pub struct LimitSession {
    book: crate::simulation::entity::limits::LimitBook,
    journal: crate::infrastructure::limits::LocalLimitsJournal,
    failed: bool,
    requires_sync: bool,
}

impl LimitSession {
    pub fn spec(&self) -> &crate::LimitSpec {
        self.book.spec()
    }

    pub fn state(&self) -> &crate::LimitState {
        self.book.state()
    }

    pub fn entries(&self) -> &[crate::LimitEntry] {
        self.book.entries()
    }

    pub fn pin(&self) -> crate::LimitPin {
        self.book.pin()
    }

    pub fn financial_ready(&self) -> bool {
        use crate::simulation::port::limits::Journal;
        !self.failed
            && !self.requires_sync
            && self.state().financial_ready()
            && self.journal.ensure_ready().is_ok()
    }

    pub fn requires_recovery(&self) -> bool {
        self.failed
    }

    pub fn verified_financial_ready_at(&self, ledger: &LedgerSession, decision_ms: u64) -> bool {
        use crate::simulation::port::ledger::Journal;
        self.financial_ready()
            && !ledger.failed
            && ledger.journal.ensure_ready().is_ok()
            && ledger.spec() == &self.spec().ledger
            && ledger.pin() == self.state().last_ledger_pin
            && self.state().last_decision_ms == Some(decision_ms)
            && self.entries().last().is_some_and(|e| {
                e.row.observation.reconciled
                    && e.row
                        .observation
                        .valuation
                        .as_ref()
                        .is_some_and(|v| v.derived.is_some())
                    && e.row.observation.checked_ledger_pin.as_ref() == Some(&ledger.pin())
            })
            && self
                .state()
                .last_valuation
                .as_ref()
                .is_some_and(|v| v.derived.is_some())
            && self.entries().iter().all(|e| {
                e.row
                    .observation
                    .valuation
                    .as_ref()
                    .is_none_or(|v| v.derived.is_some())
            })
    }

    pub fn observe_ledger(
        &mut self,
        ledger: &LedgerSession,
        id: &str,
        decision_ms: u64,
        reconciled: bool,
        market: Option<crate::ExitValuationMarket<'_>>,
    ) -> Result<crate::LimitOutcome, Error> {
        use crate::simulation::{entity::limits::derive, port::ledger::Journal};
        if ledger.failed
            || ledger.journal.ensure_ready().is_err()
            || ledger.spec() != &self.spec().ledger
            || ledger
                .ledger
                .verify_prefix(&self.state().last_ledger_pin)
                .is_err()
        {
            self.requires_sync = true;
            return Err(Error::LimitsIntegrity);
        }
        let valuation = match derive(self.spec(), &ledger.ledger, decision_ms, market) {
            Ok(value) => value,
            Err(error) => {
                self.requires_sync = true;
                return Err(error);
            }
        };
        self.apply_observation(crate::LimitObservation {
            id: id.into(),
            decision_ms,
            valuation,
            reconciled,
            checked_ledger_pin: (ledger.ledger.last_available_ms() <= decision_ms)
                .then(|| ledger.pin()),
            position_event: None,
        })
    }

    pub fn admit_entry(
        &mut self,
        ledger: &LedgerSession,
        protection: &ProtectionSession,
        lot: crate::LotCostRequest<'_>,
    ) -> Result<crate::EntryDecision, Error> {
        use crate::{
            EntryDecision, EntryDenial, F1SizingRequest, GridDisposition, PositionGateEvent,
            simulation::entity::limits::{entry_denial, make_intent},
        };
        let Some(candidate) = protection.state.admission_candidate() else {
            return Ok(EntryDecision::Denied(EntryDenial::NoCandidate));
        };
        if let Some(reason) = entry_denial(self.state(), &ledger.ledger, candidate) {
            return Ok(EntryDecision::Denied(reason));
        }
        if !self.verified_financial_ready_at(ledger, candidate.decision_ms) {
            return Ok(EntryDecision::Denied(EntryDenial::FinancialNotReady));
        }
        if candidate.symbol != self.spec().ledger.symbol
            || candidate.symbol != lot.spec.symbol
            || candidate.side != lot.side
            || candidate.reference != lot.reference_price
            || candidate.stop != lot.stop_price
            || candidate.tick != lot.spec.tick_size
            || candidate.decision_ms != lot.as_of_ms
            || candidate.mark != lot.mark.price
            || candidate.mark_effective_ms != lot.mark.effective_at_ms
            || candidate.mark_available_ms != lot.mark.available_at_ms
            || candidate.mark_receipt != lot.mark.receipt
            || lot.max_quote_age_ms > self.spec().max_valuation_age_ms
            || candidate
                .decision_ms
                .saturating_sub(candidate.reference_effective_ms)
                > self.spec().max_valuation_age_ms
        {
            return Ok(EntryDecision::Denied(EntryDenial::CandidateMismatch));
        }
        let request = F1SizingRequest {
            lot,
            volatility: candidate.atr,
            conservative_equity: self
                .state()
                .current_equity
                .ok_or(Error::InvalidPositionGate)?,
            day_start_equity: self
                .state()
                .day
                .baseline
                .ok_or(Error::InvalidPositionGate)?,
            free_balance: ledger.view().free_balance,
        };
        let report = assess_f1_size(request)?;
        if report.disposition != GridDisposition::ScenarioCandidate {
            return Ok(EntryDecision::Denied(EntryDenial::SizingRejected));
        }
        let intent = make_intent(self.state(), &ledger.ledger, candidate, &report)?;
        let outcome = self.apply_observation(crate::LimitObservation {
            id: format!("gate-admit:{}", candidate.signal_ms),
            decision_ms: candidate.decision_ms,
            valuation: None,
            reconciled: true,
            checked_ledger_pin: Some(ledger.pin()),
            position_event: Some(PositionGateEvent::Admit(Box::new(intent.clone()))),
        })?;
        match outcome {
            crate::LimitOutcome::Applied { .. } => Ok(EntryDecision::Admitted(Box::new(intent))),
            crate::LimitOutcome::Duplicate { .. } => {
                Ok(EntryDecision::Denied(EntryDenial::AlreadyConsumed))
            }
            crate::LimitOutcome::Conflict { .. } => {
                Ok(EntryDecision::Denied(EntryDenial::JournalConflict))
            }
        }
    }

    pub fn finalize_entry(
        &mut self,
        ledger: &LedgerSession,
        intent_id: &str,
        decision_ms: u64,
        fills_complete: bool,
    ) -> Result<crate::LimitOutcome, Error> {
        use crate::{
            PositionGateEvent, PositionGatePhase,
            simulation::{
                entity::limits::reconcile_opening,
                port::{ledger::Journal as LedgerJournal, limits::Journal as LimitsJournal},
            },
        };
        if !fills_complete
            || self.failed
            || ledger.failed
            || LimitsJournal::ensure_ready(&self.journal).is_err()
            || LedgerJournal::ensure_ready(&ledger.journal).is_err()
            || ledger.spec() != &self.spec().ledger
            || ledger.ledger.last_available_ms() > decision_ms
            || ledger
                .ledger
                .verify_prefix(&self.state().last_ledger_pin)
                .is_err()
        {
            self.requires_sync = true;
            return Err(Error::InvalidPositionGate);
        }
        if let Some(entry) = self.entries().iter().rev().find(|e| {
            e.row.observation.decision_ms == decision_ms
            && e.row.observation.checked_ledger_pin.as_ref() == Some(&ledger.pin())
            && matches!(&e.row.observation.position_event, Some(PositionGateEvent::FinalizeOpening(f)) if f.intent_id == intent_id)
        }) {
            return Ok(crate::LimitOutcome::Duplicate { ordinal: entry.row.ordinal });
        }
        let Some(gate) = &self.state().position_gate else {
            return Err(Error::InvalidPositionGate);
        };
        if gate.phase != PositionGatePhase::EntryPending || gate.entry.intent_id != intent_id {
            return Err(Error::InvalidPositionGate);
        }
        let finalization = match reconcile_opening(gate, &ledger.ledger, decision_ms) {
            Ok(finalization) => finalization,
            Err(error) => {
                self.requires_sync = true;
                return Err(error);
            }
        };
        self.apply_observation(crate::LimitObservation {
            id: format!("gate-open-final:{}", gate.entry.candidate.signal_ms),
            decision_ms,
            valuation: None,
            reconciled: true,
            checked_ledger_pin: Some(ledger.pin()),
            position_event: Some(PositionGateEvent::FinalizeOpening(finalization)),
        })
    }

    pub fn request_reduction(
        &mut self,
        ledger: &LedgerSession,
        decision_ms: u64,
        market: Option<crate::ExitValuationMarket<'_>>,
        trend: Option<&TrendSession>,
    ) -> Result<crate::ReductionDecision, Error> {
        use crate::{
            PositionGateEvent, PositionGatePhase, ReductionDecision, ReductionDenial,
            simulation::{
                entity::limits::{build_assessment, verified_open},
                port::{ledger::Journal as LedgerJournal, limits::Journal as LimitsJournal},
            },
        };
        let prior_reasons = self
            .state()
            .position_gate
            .as_ref()
            .and_then(|g| g.reduction.as_ref())
            .map_or_else(Vec::new, |r| r.reasons.clone());
        if self.failed || LimitsJournal::ensure_ready(&self.journal).is_err() {
            self.requires_sync = true;
            return Ok(ReductionDecision::Waiting {
                reason: ReductionDenial::StorageUnavailable,
                reasons: prior_reasons,
            });
        }
        if ledger.failed
            || LedgerJournal::ensure_ready(&ledger.journal).is_err()
            || ledger.spec() != &self.spec().ledger
            || ledger.ledger.last_available_ms() > decision_ms
            || ledger
                .ledger
                .verify_prefix(&self.state().last_ledger_pin)
                .is_err()
        {
            self.requires_sync = true;
            return Ok(ReductionDecision::Waiting {
                reason: ReductionDenial::UntrackedLedger,
                reasons: prior_reasons,
            });
        }
        let Some(gate) = &self.state().position_gate else {
            return Ok(ReductionDecision::Waiting {
                reason: if ledger.view().open_quantity.is_zero() && !ledger.view().opening {
                    ReductionDenial::NoPosition
                } else {
                    ReductionDenial::UntrackedLedger
                },
                reasons: prior_reasons,
            });
        };

        if !matches!(
            gate.phase,
            PositionGatePhase::Open | PositionGatePhase::ExitPending
        ) {
            return Ok(ReductionDecision::Waiting {
                reason: if gate.phase == PositionGatePhase::EntryPending {
                    ReductionDenial::Pending
                } else if ledger.view().open_quantity.is_zero() && !ledger.view().opening {
                    ReductionDenial::NoPosition
                } else {
                    ReductionDenial::UntrackedLedger
                },
                reasons: prior_reasons,
            });
        }
        if self
            .state()
            .last_decision_ms
            .is_some_and(|last| decision_ms < last)
        {
            return Ok(ReductionDecision::Waiting {
                reason: ReductionDenial::AwaitFreshQuote,
                reasons: prior_reasons,
            });
        }
        if !verified_open(gate, &ledger.ledger, decision_ms) {
            return Ok(ReductionDecision::Waiting {
                reason: if gate.phase == PositionGatePhase::ExitPending {
                    ReductionDenial::Pending
                } else {
                    ReductionDenial::UntrackedLedger
                },
                reasons: prior_reasons,
            });
        }
        let (assessment, decision) = build_assessment(
            self.spec(),
            self.state(),
            &ledger.ledger,
            decision_ms,
            market,
            trend.and_then(|t| t.last_report.as_ref()),
        )?;
        if let Some(assessment) = assessment {
            let outcome = self.apply_observation(crate::LimitObservation {
                id: format!(
                    "gate-reduce:{}:{}",
                    gate.entry.candidate.signal_ms,
                    self.pin().rows + 1
                ),
                decision_ms,
                valuation: None,
                reconciled: true,
                checked_ledger_pin: Some(ledger.pin()),
                position_event: Some(PositionGateEvent::AssessReduction(Box::new(assessment))),
            })?;
            if !matches!(outcome, crate::LimitOutcome::Applied { .. }) {
                return Ok(ReductionDecision::Waiting {
                    reason: ReductionDenial::JournalConflict,
                    reasons: prior_reasons,
                });
            }
        }
        Ok(decision)
    }

    pub fn finalize_reduction(
        &mut self,
        ledger: &LedgerSession,
        intent_id: &str,
        decision_ms: u64,
        fills_complete: bool,
    ) -> Result<crate::LimitOutcome, Error> {
        use crate::{
            PositionGateEvent, PositionGatePhase,
            simulation::{
                entity::limits::reconcile_reduction,
                port::{ledger::Journal as LedgerJournal, limits::Journal as LimitsJournal},
            },
        };
        if !fills_complete
            || self.failed
            || ledger.failed
            || LimitsJournal::ensure_ready(&self.journal).is_err()
            || LedgerJournal::ensure_ready(&ledger.journal).is_err()
            || ledger.spec() != &self.spec().ledger
            || ledger.ledger.last_available_ms() > decision_ms
            || ledger
                .ledger
                .verify_prefix(&self.state().last_ledger_pin)
                .is_err()
        {
            self.requires_sync = true;
            return Err(Error::InvalidPositionGate);
        }
        if let Some(entry) = self.entries().iter().rev().find(|e| {
            e.row.observation.decision_ms == decision_ms
            && e.row.observation.checked_ledger_pin.as_ref() == Some(&ledger.pin())
            && matches!(&e.row.observation.position_event, Some(PositionGateEvent::FinalizeReduction(f)) if f.intent_id == intent_id)
        }) {
            return Ok(crate::LimitOutcome::Duplicate { ordinal: entry.row.ordinal });
        }
        let gate = self
            .state()
            .position_gate
            .as_ref()
            .ok_or(Error::InvalidPositionGate)?;
        if gate.phase != PositionGatePhase::ExitPending {
            return Err(Error::InvalidPositionGate);
        }
        let finalization = reconcile_reduction(gate, &ledger.ledger, intent_id, decision_ms)?;
        self.apply_observation(crate::LimitObservation {
            id: format!("gate-reduce-final:{}", intent_id),
            decision_ms,
            valuation: None,
            reconciled: true,
            checked_ledger_pin: Some(ledger.pin()),
            position_event: Some(PositionGateEvent::FinalizeReduction(finalization)),
        })
    }

    pub fn apply(
        &mut self,
        observation: crate::LimitObservation,
    ) -> Result<crate::LimitOutcome, Error> {
        if observation.position_event.is_some()
            || observation.checked_ledger_pin.is_some()
            || observation
                .valuation
                .as_ref()
                .is_some_and(|v| v.derived.is_some())
        {
            self.requires_sync = true;
            return Err(Error::InvalidLimits);
        }
        self.apply_observation(observation)
    }

    fn apply_observation(
        &mut self,
        observation: crate::LimitObservation,
    ) -> Result<crate::LimitOutcome, Error> {
        use crate::simulation::command::record_limits::{Command, Handler};
        if self.failed {
            return Err(Error::LimitsStorage);
        }
        let reconciled = observation.reconciled;
        let result = Handler.handle(Command {
            book: &mut self.book,
            journal: &mut self.journal,
            observation,
        });
        match &result {
            Ok(crate::LimitOutcome::Applied { .. })
                if reconciled && self.state().technical.is_none() =>
            {
                self.requires_sync = false;
            }
            Err(Error::LimitsStorage | Error::LimitsCapacity) => {
                self.failed = true;
                self.requires_sync = true;
            }
            Err(_) | Ok(crate::LimitOutcome::Conflict { .. }) => self.requires_sync = true,
            _ => {}
        }
        result
    }
}

pub fn create_limits(
    path: &std::path::Path,
    spec: crate::LimitSpec,
) -> Result<LimitSession, Error> {
    let book = crate::simulation::entity::limits::LimitBook::new(spec)?;
    let journal = crate::infrastructure::limits::LocalLimitsJournal::create(path, &book)?;
    Ok(LimitSession {
        book,
        journal,
        failed: false,
        requires_sync: true,
    })
}

pub fn open_limits(
    path: &std::path::Path,
    expected: &crate::LimitPin,
) -> Result<LimitSession, Error> {
    let (journal, book) = crate::infrastructure::limits::LocalLimitsJournal::open(path, expected)?;
    Ok(LimitSession {
        book,
        journal,
        failed: false,
        requires_sync: true,
    })
}

pub fn assess_screen_bar(
    input: crate::ScreenBarRequest<'_>,
) -> Result<crate::ScreenBarReport, Error> {
    use crate::simulation::command::assess_screen_bar::{Command, Handler};
    Handler.handle(Command { input })
}

pub struct ScreenCandidateSession {
    state: crate::simulation::entity::screen::CandidateState,
    failed: bool,
}

impl ScreenCandidateSession {
    pub fn observe(
        &mut self,
        input: crate::ScreenCandidateInput<'_>,
    ) -> Result<crate::ScreenCandidateReport, Error> {
        use crate::simulation::command::observe_screen_candidate::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_screen_candidates(
    symbol: &str,
    availability: crate::DatasetAvailability,
    start_ms: u64,
    latency: crate::ScreenLatency,
) -> Result<ScreenCandidateSession, Error> {
    Ok(ScreenCandidateSession {
        state: crate::simulation::entity::screen::CandidateState::new(
            symbol,
            availability,
            start_ms,
            latency,
        )?,
        failed: false,
    })
}

pub struct ScreenEntrySession {
    state: crate::simulation::entity::screen::EntryState,
    failed: bool,
}

impl ScreenEntrySession {
    pub fn observe(
        &mut self,
        input: crate::ScreenCandidateInput<'_>,
    ) -> Result<crate::ScreenCandidateReport, Error> {
        use crate::simulation::command::observe_screen_entry::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn resolve(
        &mut self,
        input: crate::ScreenEntryInput<'_>,
    ) -> Result<crate::ScreenEntryReport, Error> {
        use crate::simulation::command::resolve_screen_entry::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_screen_entries(
    symbol: &str,
    availability: crate::DatasetAvailability,
    start_ms: u64,
    latency: crate::ScreenLatency,
    scenario: crate::ScreenEntryScenario,
) -> Result<ScreenEntrySession, Error> {
    Ok(ScreenEntrySession {
        state: crate::simulation::entity::screen::EntryState::new(
            symbol,
            availability,
            start_ms,
            latency,
            scenario,
        )?,
        failed: false,
    })
}

pub struct ScreenArchiveSession<'a> {
    state: crate::simulation::entity::screen::ArchiveState<'a>,
    failed: bool,
}

impl ScreenArchiveSession<'_> {
    pub fn header(&self) -> &crate::ScreenArchiveHeader {
        self.state.header()
    }

    pub fn observe(
        &mut self,
        input: crate::ScreenArchiveInput<'_>,
    ) -> Result<crate::ScreenArchiveReport, Error> {
        use crate::simulation::command::observe_screen_archive::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_screen_archive_candidates(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
) -> Result<ScreenArchiveSession<'_>, Error> {
    Ok(ScreenArchiveSession {
        state: crate::simulation::entity::screen::ArchiveState::new(dataset, request)?,
        failed: false,
    })
}

pub struct FoldCandidateSession<'a> {
    state: crate::simulation::entity::screen::FoldCandidateState<'a>,
    failed: bool,
}

impl FoldCandidateSession<'_> {
    pub fn header(&self) -> &crate::FoldCandidateHeader {
        self.state.header()
    }

    pub fn observe(
        &mut self,
        expected_start_ms: u64,
        costs: Option<&crate::ScreenCosts>,
    ) -> Result<crate::FoldCandidateObservation, Error> {
        use crate::simulation::command::observe_fold_candidate::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            expected_start_ms,
            costs,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_selection_candidates<'a>(
    fold: &crate::SelectionFold,
    current: &'a crate::VerifiedDataset,
    previous: Option<(&crate::VerifiedDataset, u16)>,
    request: crate::ScreenArchiveRequest,
) -> Result<FoldCandidateSession<'a>, Error> {
    Ok(FoldCandidateSession {
        state: crate::simulation::entity::screen::FoldCandidateState::new(
            fold, current, previous, request,
        )?,
        failed: false,
    })
}

pub struct FoldOpeningSession<'a> {
    state: crate::simulation::entity::screen::FoldOpeningState<'a>,
    failed: bool,
}

impl FoldOpeningSession<'_> {
    pub fn source_header(&self) -> &crate::FoldCandidateHeader {
        self.state.source_header()
    }

    pub fn scenario(&self) -> &crate::FoldOpeningScenario {
        self.state.scenario()
    }

    pub fn phase(&self) -> crate::FoldOpeningPhase {
        self.state.phase()
    }

    pub fn position(&self) -> Option<&crate::ScreenOpenPosition> {
        self.state.position()
    }

    pub fn observe(
        &mut self,
        expected_start_ms: u64,
    ) -> Result<crate::FoldOpeningObservation, Error> {
        use crate::simulation::command::observe_fold_opening::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            expected_start_ms,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn resolve_reduction(
        &mut self,
        as_of_ms: u64,
    ) -> Result<crate::FoldReductionResolution, Error> {
        use crate::simulation::command::resolve_fold_reduction::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            as_of_ms,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn resolve(&mut self, as_of_ms: u64) -> Result<crate::FoldOpeningResolution, Error> {
        use crate::simulation::command::resolve_fold_opening::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            as_of_ms,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_selection_opening<'a>(
    fold: &crate::SelectionFold,
    current: &'a crate::VerifiedDataset,
    previous: Option<(&crate::VerifiedDataset, u16)>,
    request: crate::ScreenArchiveRequest,
    scenario: crate::FoldOpeningScenario,
) -> Result<FoldOpeningSession<'a>, Error> {
    Ok(FoldOpeningSession {
        state: crate::simulation::entity::screen::FoldOpeningState::new(
            fold, current, previous, request, scenario,
        )?,
        failed: false,
    })
}

pub struct ScreenArchiveEntrySession<'a> {
    state: crate::simulation::entity::screen::ArchiveEntryState<'a>,
    failed: bool,
}

impl ScreenArchiveEntrySession<'_> {
    pub fn header(&self) -> &crate::ScreenArchiveHeader {
        self.state.header()
    }

    pub fn observe(
        &mut self,
        input: crate::ScreenArchiveInput<'_>,
    ) -> Result<crate::ScreenArchiveReport, Error> {
        use crate::simulation::command::observe_screen_archive_entry::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn resolve(&mut self, as_of_ms: u64) -> Result<crate::ScreenArchiveEntryReport, Error> {
        use crate::simulation::command::resolve_screen_archive_entry::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            as_of_ms,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_screen_archive_entries(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
) -> Result<ScreenArchiveEntrySession<'_>, Error> {
    Ok(ScreenArchiveEntrySession {
        state: crate::simulation::entity::screen::ArchiveEntryState::new(
            dataset, request, scenario,
        )?,
        failed: false,
    })
}

pub fn assess_screen_size(
    input: crate::ScreenSizingRequest<'_>,
) -> Result<crate::ScreenSizingReport, Error> {
    use crate::simulation::command::assess_screen_size::{Command, Handler};
    Handler.handle(Command { input })
}

pub struct ScreenArchivePositionSession<'a> {
    state: crate::simulation::entity::screen::ArchivePositionState<'a>,
    failed: bool,
}

impl ScreenArchivePositionSession<'_> {
    pub fn header(&self) -> &crate::ScreenArchiveHeader {
        self.state.header()
    }

    pub fn account(&self) -> &crate::ScreenArchiveAccountScenario {
        self.state.account()
    }

    pub fn open_position(&self) -> Option<&crate::ScreenArchivePositionResolution> {
        self.state.open_position()
    }

    pub fn observe(
        &mut self,
        input: crate::ScreenArchivePositionInput<'_>,
    ) -> Result<crate::ScreenArchivePositionObservation, Error> {
        use crate::simulation::command::observe_screen_archive_position::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            input,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn resolve(
        &mut self,
        as_of_ms: u64,
    ) -> Result<crate::ScreenArchivePositionResolution, Error> {
        use crate::simulation::command::resolve_screen_archive_position::{Command, Handler};
        if self.failed {
            return Err(Error::InvalidScreen);
        }
        let result = Handler.handle(Command {
            state: &mut self.state,
            as_of_ms,
        });
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

pub fn create_screen_archive_positions(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
    account: crate::ScreenArchiveAccountScenario,
) -> Result<ScreenArchivePositionSession<'_>, Error> {
    Ok(ScreenArchivePositionSession {
        state: crate::simulation::entity::screen::ArchivePositionState::new(
            dataset, request, scenario, account, None, None, None,
        )?,
        failed: false,
    })
}

pub fn create_screen_archive_minute_positions(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
    account: crate::ScreenArchiveAccountScenario,
    minute_clock: crate::ScreenArchiveMinuteClock,
) -> Result<ScreenArchivePositionSession<'_>, Error> {
    Ok(ScreenArchivePositionSession {
        state: crate::simulation::entity::screen::ArchivePositionState::new(
            dataset,
            request,
            scenario,
            account,
            Some(minute_clock),
            None,
            None,
        )?,
        failed: false,
    })
}

pub fn create_screen_archive_funding_positions(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
    account: crate::ScreenArchiveAccountScenario,
    minute_clock: Option<crate::ScreenArchiveMinuteClock>,
    funding_clock: crate::ScreenArchiveFundingClock,
) -> Result<ScreenArchivePositionSession<'_>, Error> {
    Ok(ScreenArchivePositionSession {
        state: crate::simulation::entity::screen::ArchivePositionState::new(
            dataset,
            request,
            scenario,
            account,
            minute_clock,
            Some(funding_clock),
            None,
        )?,
        failed: false,
    })
}

pub fn create_screen_archive_exit_positions(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
    account: crate::ScreenArchiveAccountScenario,
    minute_clock: Option<crate::ScreenArchiveMinuteClock>,
    funding_clock: Option<crate::ScreenArchiveFundingClock>,
    exit_scenario: crate::ScreenArchiveExitScenario,
) -> Result<ScreenArchivePositionSession<'_>, Error> {
    Ok(ScreenArchivePositionSession {
        state: crate::simulation::entity::screen::ArchivePositionState::new(
            dataset,
            request,
            scenario,
            account,
            minute_clock,
            funding_clock,
            Some(exit_scenario),
        )?,
        failed: false,
    })
}

pub fn create_screen_archive_financial_positions(
    dataset: &crate::VerifiedDataset,
    request: crate::ScreenArchiveRequest,
    scenario: crate::ScreenEntryScenario,
    account: crate::ScreenArchiveAccountScenario,
    mode: crate::ScreenArchiveFinancialMode,
) -> Result<ScreenArchivePositionSession<'_>, Error> {
    Ok(ScreenArchivePositionSession {
        state: crate::simulation::entity::screen::ArchivePositionState::new(
            dataset,
            request,
            scenario,
            account,
            mode.minute_clock,
            Some(mode.funding_clock),
            Some(mode.exit_scenario),
        )?
        .with_financial_scenario(mode.financial_scenario)?,
        failed: false,
    })
}
