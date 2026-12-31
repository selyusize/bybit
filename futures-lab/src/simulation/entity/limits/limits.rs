use super::{
    LimitEntry, LimitHalt, LimitObservation, LimitPin, LimitRow, LimitSpec, LimitState,
    LimitTechnical, LimitValuation, PeriodLimit,
};
use crate::{
    Error,
    simulation::entity::{decimal_grid::multiply, ledger::Ledger},
};
use rust_decimal::Decimal;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const DAY: u64 = 86_400_000;
const WEEK: u64 = 7 * DAY;
const MAX_ENTRIES: usize = 16_384;
const LEGACY_VERSION: u8 = 1;
const DERIVED_VERSION: u8 = 2;
const GATE_VERSION: u8 = 3;
const REDUCTION_VERSION: u8 = 4;

pub(crate) enum Prepared {
    Duplicate(u64),
    New(Box<Change>),
}

pub(crate) struct Change {
    pub entry: LimitEntry,
    fingerprint: String,
}

pub(crate) struct LimitBook {
    spec: LimitSpec,
    state: LimitState,
    genesis: String,
    entries: Vec<LimitEntry>,
    seen: BTreeMap<String, BTreeMap<String, u64>>,
}

fn hash<T: Serialize>(tag: &[u8], previous: &[u8], data: &T) -> Result<String, Error> {
    let bytes = serde_json::to_vec(data).map_err(|_| Error::LimitsIntegrity)?;
    let mut sha = Sha256::new();
    sha.update(tag);
    sha.update(previous);
    sha.update(bytes);
    Ok(hex::encode(sha.finalize()))
}

fn initial_period(start_ms: u64, run_start: u64, equity: Decimal) -> PeriodLimit {
    PeriodLimit {
        start_ms,
        baseline: Some(equity),
        baseline_effective_ms: Some(run_start),
        baseline_receipt: None,
        partial_run_start: start_ms != run_start,
        loss_latched: false,
        awaiting_reconciliation: false,
    }
}

fn week_start(anchor: u64, at: u64) -> u64 {
    anchor + (at - anchor) / WEEK * WEEK
}

fn roll_period(period: &mut PeriodLimit, start_ms: u64) {
    if start_ms != period.start_ms {
        let waiting = period.locked();
        *period = PeriodLimit {
            start_ms,
            baseline: None,
            baseline_effective_ms: None,
            baseline_receipt: None,
            partial_run_start: false,
            loss_latched: false,
            awaiting_reconciliation: waiting,
        };
    }
}

fn evaluate_period(
    period: &mut PeriodLimit,
    valuation: &LimitValuation,
    reconciled: bool,
    remaining_fraction: Decimal,
) -> Result<(), Error> {
    if period.baseline.is_none() && valuation.effective_at_ms == period.start_ms {
        period.baseline = Some(valuation.equity);
        period.baseline_effective_ms = Some(valuation.effective_at_ms);
        period.baseline_receipt = Some(valuation.receipt.clone());
    }
    if let Some(baseline) = period.baseline {
        if baseline <= Decimal::ZERO || valuation.equity <= multiply(baseline, remaining_fraction)?
        {
            period.loss_latched = true;
        }
        if reconciled {
            period.awaiting_reconciliation = false;
        }
    }
    Ok(())
}

fn latch(state: &mut LimitState, reason: LimitHalt) {
    if !state.halt_reasons.contains(&reason) {
        state.halt_reasons.push(reason);
    }
}

fn unknown(state: &mut LimitState, reason: LimitTechnical) {
    state.current_equity = None;
    state.technical = Some(reason);
    state.unknown_valuation_seen = true;
}

fn advance(
    spec: &LimitSpec,
    state: &mut LimitState,
    observation: &LimitObservation,
) -> Result<(), Error> {
    let now = observation.decision_ms;
    if now < spec.start_ms || state.last_decision_ms.is_some_and(|last| now < last) {
        return Err(Error::LimitsClock);
    }
    state.last_decision_ms = Some(now);
    roll_period(&mut state.day, now / DAY * DAY);
    roll_period(&mut state.week, week_start(spec.week_anchor_ms, now));
    if let Some(pin) = &observation.checked_ledger_pin {
        if pin.journal_sha256.len() != 64
            || !pin.journal_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || observation
                .valuation
                .as_ref()
                .is_some_and(|v| &v.ledger_pin != pin || v.derived.is_none())
        {
            return Err(Error::LimitsIntegrity);
        }
        if pin.rows < state.last_ledger_pin.rows {
            unknown(state, LimitTechnical::LedgerRegression);
            return Ok(());
        }
        if pin.rows == state.last_ledger_pin.rows && pin != &state.last_ledger_pin {
            latch(state, LimitHalt::LedgerConflict);
            unknown(state, LimitTechnical::InvalidValuation);
            return Ok(());
        }
        state.last_ledger_pin = pin.clone();
    } else if observation
        .valuation
        .as_ref()
        .is_some_and(|v| v.derived.is_some())
    {
        return Err(Error::LimitsIntegrity);
    }
    let Some(value) = &observation.valuation else {
        unknown(state, LimitTechnical::MissingValuation);
        return Ok(());
    };
    if value.effective_at_ms < spec.start_ms
        || value.available_at_ms < value.effective_at_ms
        || value.available_at_ms > now
        || value.receipt.trim().is_empty()
        || value.receipt.len() > 512
        || value.ledger_pin.journal_sha256.len() != 64
        || !value
            .ledger_pin
            .journal_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
    {
        unknown(state, LimitTechnical::InvalidValuation);
        return Ok(());
    }
    if now - value.effective_at_ms > spec.max_valuation_age_ms
        || state.last_valuation.as_ref().is_some_and(|last| {
            value.effective_at_ms < last.effective_at_ms
                || value.available_at_ms < last.available_at_ms
        })
    {
        unknown(state, LimitTechnical::StaleValuation);
        return Ok(());
    }
    if value.ledger_pin.rows < state.last_ledger_pin.rows {
        unknown(state, LimitTechnical::LedgerRegression);
        return Ok(());
    }
    if value.ledger_pin.rows == state.last_ledger_pin.rows
        && value.ledger_pin != state.last_ledger_pin
    {
        latch(state, LimitHalt::LedgerConflict);
        unknown(state, LimitTechnical::InvalidValuation);
        return Ok(());
    }
    if value.derived.is_some() && !super::valuation::consistent(value)? {
        return Err(Error::LimitsIntegrity);
    }
    if value.equity <= Decimal::ZERO {
        latch(state, LimitHalt::CapitalExhausted);
    }
    state.high_water = state.high_water.max(value.equity);
    if value.equity <= multiply(state.high_water, Decimal::new(95, 2))? {
        latch(state, LimitHalt::Drawdown);
    }
    evaluate_period(
        &mut state.day,
        value,
        observation.reconciled,
        Decimal::new(99, 2),
    )?;
    evaluate_period(
        &mut state.week,
        value,
        observation.reconciled,
        Decimal::new(98, 2),
    )?;
    state.current_equity = Some(value.equity);
    state.last_ledger_pin = value.ledger_pin.clone();
    state.last_valuation = Some(value.clone());
    if observation.reconciled {
        state.technical = None;
    }
    Ok(())
}

impl LimitBook {
    pub(crate) fn new(mut spec: LimitSpec) -> Result<Self, Error> {
        if spec.start_ms == 0
            || spec.week_anchor_ms == 0
            || spec.week_anchor_ms > spec.start_ms
            || spec.max_valuation_age_ms == 0
        {
            return Err(Error::InvalidLimits);
        }
        let ledger = Ledger::new(spec.ledger).map_err(|_| Error::InvalidLimits)?;
        spec.ledger = ledger.spec().clone();
        let initial = spec.ledger.initial_balance;
        let genesis = hash(b"F1-limits-v1-header\0", b"", &spec)?;
        let state = LimitState {
            high_water: initial,
            current_equity: None,
            day: initial_period(spec.start_ms / DAY * DAY, spec.start_ms, initial),
            week: initial_period(
                week_start(spec.week_anchor_ms, spec.start_ms),
                spec.start_ms,
                initial,
            ),
            halt_reasons: vec![],
            technical: Some(LimitTechnical::AwaitingReconciliation),
            unknown_valuation_seen: false,
            last_decision_ms: None,
            last_valuation: None,
            last_ledger_pin: ledger.pin(),
            position_gate: None,
        };
        Ok(Self {
            spec,
            state,
            genesis,
            entries: Vec::new(),
            seen: BTreeMap::new(),
        })
    }

    pub(crate) fn spec(&self) -> &LimitSpec {
        &self.spec
    }

    pub(crate) fn state(&self) -> &LimitState {
        &self.state
    }

    pub(crate) fn entries(&self) -> &[LimitEntry] {
        &self.entries
    }

    pub(crate) fn pin(&self) -> LimitPin {
        LimitPin {
            rows: self.entries.len() as u64,
            journal_sha256: self
                .entries
                .last()
                .map_or_else(|| self.genesis.clone(), |entry| entry.chain_sha256.clone()),
        }
    }

    pub(crate) fn verify_prefix(&self, pin: &LimitPin) -> Result<(), Error> {
        let actual = if pin.rows == 0 {
            &self.genesis
        } else {
            &self
                .entries
                .get(usize::try_from(pin.rows - 1).map_err(|_| Error::LimitsIntegrity)?)
                .ok_or(Error::LimitsIntegrity)?
                .chain_sha256
        };
        if &pin.journal_sha256 != actual {
            return Err(Error::LimitsIntegrity);
        }
        Ok(())
    }

    pub(crate) fn prepare(&self, observation: LimitObservation) -> Result<Prepared, Error> {
        if observation.id.is_empty()
            || observation.id.len() > 128
            || observation
                .id
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(Error::InvalidLimits);
        }
        let fingerprint = hash(b"F1-limits-v1-observation\0", b"", &observation)?;
        let seen = self.seen.get(&observation.id);
        if let Some(ordinal) = seen.and_then(|by_hash| by_hash.get(&fingerprint)) {
            return Ok(Prepared::Duplicate(*ordinal));
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::LimitsCapacity);
        }
        let conflict = seen.is_some();
        let mut state = self.state.clone();
        if conflict {
            latch(&mut state, LimitHalt::ObservationConflict);
        } else if observation.position_event.is_some() {
            super::advance_gate(&self.spec, &mut state, &observation, &self.entries)?;
        } else {
            advance(&self.spec, &mut state, &observation)?;
        }
        let version = if matches!(
            &observation.position_event,
            Some(
                super::PositionGateEvent::AssessReduction(_)
                    | super::PositionGateEvent::FinalizeReduction(_)
            )
        ) || self
            .entries
            .last()
            .is_some_and(|e| e.row.version == REDUCTION_VERSION)
        {
            REDUCTION_VERSION
        } else if observation.position_event.is_some()
            || self
                .entries
                .last()
                .is_some_and(|e| e.row.version == GATE_VERSION)
        {
            GATE_VERSION
        } else if observation.checked_ledger_pin.is_some()
            || observation
                .valuation
                .as_ref()
                .is_some_and(|v| v.derived.is_some())
            || self
                .entries
                .last()
                .is_some_and(|e| e.row.version == DERIVED_VERSION)
        {
            DERIVED_VERSION
        } else {
            LEGACY_VERSION
        };
        let row = LimitRow {
            version,
            ordinal: self.entries.len() as u64 + 1,
            observation,
            conflict,
            state,
        };
        let chain_sha256 = hash(
            match version {
                LEGACY_VERSION => b"F1-limits-v1-row\0",
                DERIVED_VERSION => b"F1-limits-v2-row\0",
                GATE_VERSION => b"F1-limits-v3-row\0",
                _ => b"F1-limits-v4-row\0",
            },
            self.pin().journal_sha256.as_bytes(),
            &row,
        )?;
        Ok(Prepared::New(Box::new(Change {
            entry: LimitEntry { row, chain_sha256 },
            fingerprint,
        })))
    }

    pub(crate) fn commit(&mut self, change: Change) {
        let entry = change.entry;
        self.seen
            .entry(entry.row.observation.id.clone())
            .or_default()
            .insert(change.fingerprint, entry.row.ordinal);
        self.state = entry.row.state.clone();
        self.entries.push(entry);
    }

    pub(crate) fn restore(&mut self, entry: LimitEntry) -> Result<(), Error> {
        let Prepared::New(expected) = self
            .prepare(entry.row.observation.clone())
            .map_err(|_| Error::LimitsIntegrity)?
        else {
            return Err(Error::LimitsIntegrity);
        };
        if serde_json::to_vec(&expected.entry).map_err(|_| Error::LimitsIntegrity)?
            != serde_json::to_vec(&entry).map_err(|_| Error::LimitsIntegrity)?
        {
            return Err(Error::LimitsIntegrity);
        }
        self.commit(*expected);
        Ok(())
    }
}
