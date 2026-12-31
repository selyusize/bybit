use super::{
    LimitEntry, LimitObservation, LimitSpec, LimitState, LimitTechnical, ReductionAssessment,
    ReductionFinalization, ReductionState,
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        f1_size::F1SizingReport,
        ledger::{Ledger, LedgerEvent, LedgerPin, PositionSide},
        lot_cost::{add, sub},
        margin::{LiquidationBoundary, MarginStatus},
        protection::{FrozenCandidate, stop_level},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionGatePhase {
    Flat,
    EntryPending,
    Open,
    ExitPending,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryIntent {
    pub candidate: FrozenCandidate,
    pub intent_id: String,
    pub epoch: u64,
    pub quantity: Decimal,
    pub ledger_pin: LedgerPin,
    pub conservative_equity: Decimal,
    pub day_start_equity: Decimal,
    pub free_balance: Decimal,
    pub loss_budget: Decimal,
    pub loss: Decimal,
    pub entry_bad: Decimal,
    pub exit_bad: Decimal,
    pub sizing_sha256: String,
    pub initial_margin: Decimal,
    pub opening_fee: Decimal,
    pub close_reserve: Decimal,
    pub funding_reserve: Decimal,
    pub free_after_reservations: Decimal,
    pub required_free_reserve: Decimal,
    pub book_receipt: String,
    pub book_effective_ms: u64,
    pub book_available_ms: u64,
    pub spec_receipt: String,
    pub spec_sha256: String,
    pub fee_revision: u64,
    pub exit_fee_revision: u64,
    pub funding_receipt: String,
    pub tier_revision: u64,
    pub tier_receipt: String,
    pub entry_tier_id: u64,
    pub mark_tier_id: u64,
    pub stressed_mark_tier_id: u64,
    pub no_positive_long_boundary: bool,
    pub liquidation_distance: Option<Decimal>,
    pub required_liquidation_buffer: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningFinalization {
    pub intent_id: String,
    pub quantity: Decimal,
    pub first_fill_ms: Option<u64>,
    pub last_fill_ms: Option<u64>,
    pub fill_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PositionGateEvent {
    Admit(Box<EntryIntent>),
    FinalizeOpening(OpeningFinalization),
    AssessReduction(Box<ReductionAssessment>),
    FinalizeReduction(ReductionFinalization),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionGateState {
    pub phase: PositionGatePhase,
    pub entry: EntryIntent,
    pub last_epoch: u64,
    pub remaining: Decimal,
    pub first_fill_ms: Option<u64>,
    pub reentry_after_ms: u64,
    pub ledger_pin: LedgerPin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduction: Option<ReductionState>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryDenial {
    NoCandidate,
    AlreadyConsumed,
    Exposure,
    UntrackedLedger,
    FinancialNotReady,
    CandidateMismatch,
    SizingRejected,
    JournalConflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", content = "result", rename_all = "snake_case")]
pub enum EntryDecision {
    Admitted(Box<EntryIntent>),
    Denied(EntryDenial),
}

fn identifier(candidate: &FrozenCandidate, epoch: u64) -> String {
    let side = match candidate.side {
        PositionSide::Long => "long",
        PositionSide::Short => "short",
    };
    format!(
        "f1-entry-{}-{}-{side}-{epoch}",
        candidate.symbol, candidate.signal_ms
    )
}

fn flat(ledger: &Ledger) -> bool {
    let view = ledger.view();
    view.position_epoch.is_none()
        && view.side.is_none()
        && !view.opening
        && view.open_quantity.is_zero()
}

pub(crate) fn entry_denial(
    state: &LimitState,
    ledger: &Ledger,
    c: &FrozenCandidate,
) -> Option<EntryDenial> {
    if let Some(gate) = &state.position_gate {
        if c.signal_ms <= gate.entry.candidate.signal_ms || c.signal_ms <= gate.reentry_after_ms {
            return Some(EntryDenial::AlreadyConsumed);
        }
        if gate.phase != PositionGatePhase::Flat {
            return Some(EntryDenial::Exposure);
        }
        if gate.ledger_pin != ledger.pin() {
            return Some(EntryDenial::UntrackedLedger);
        }
    } else if ledger.pin().rows != 0 {
        return Some(EntryDenial::UntrackedLedger);
    }
    if !flat(ledger) {
        return Some(EntryDenial::Exposure);
    }
    None
}

pub(crate) fn make_intent(
    state: &LimitState,
    ledger: &Ledger,
    candidate: &FrozenCandidate,
    report: &F1SizingReport,
) -> Result<EntryIntent, Error> {
    let selected = report.selected.as_ref().ok_or(Error::InvalidPositionGate)?;
    if !selected.reasons.is_empty() || !selected.cost.reasons.is_empty() {
        return Err(Error::InvalidPositionGate);
    }
    let margin = selected
        .current_margin
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?;
    let stress = selected
        .stressed_margin
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?;
    if margin.status != MarginStatus::WithinModel || stress.status != MarginStatus::WithinModel {
        return Err(Error::InvalidPositionGate);
    }
    let epoch = state
        .position_gate
        .as_ref()
        .map_or(0, |g| g.last_epoch)
        .checked_add(1)
        .ok_or(Error::Arithmetic)?;
    let sizing_bytes = serde_json::to_vec(report).map_err(|_| Error::LimitsIntegrity)?;
    Ok(EntryIntent {
        candidate: candidate.clone(),
        intent_id: identifier(candidate, epoch),
        epoch,
        quantity: selected.cost.quantity,
        ledger_pin: ledger.pin(),
        conservative_equity: report.conservative_equity,
        day_start_equity: report.day_start_equity,
        free_balance: report.free_balance,
        loss_budget: report.loss_budget,
        loss: selected
            .loss_with_fee_rounding
            .ok_or(Error::InvalidPositionGate)?,
        entry_bad: selected.cost.entry_bad.ok_or(Error::InvalidPositionGate)?,
        exit_bad: selected.cost.exit_bad.ok_or(Error::InvalidPositionGate)?,
        sizing_sha256: hex::encode(Sha256::digest(sizing_bytes)),
        initial_margin: selected.initial_margin.ok_or(Error::InvalidPositionGate)?,
        opening_fee: selected.opening_fee.ok_or(Error::InvalidPositionGate)?,
        close_reserve: selected.close_reserve.ok_or(Error::InvalidPositionGate)?,
        funding_reserve: selected
            .cost
            .funding_reserve
            .ok_or(Error::InvalidPositionGate)?,
        free_after_reservations: selected
            .free_after_reservations
            .ok_or(Error::InvalidPositionGate)?,
        required_free_reserve: report.required_free_reserve,
        book_receipt: selected.cost.book_receipt.clone(),
        book_effective_ms: selected.cost.book_effective_at_ms,
        book_available_ms: selected.cost.book_available_at_ms,
        spec_receipt: selected.cost.spec_receipt.clone(),
        spec_sha256: selected.cost.spec_sha256.clone(),
        fee_revision: selected.cost.fee_revision,
        exit_fee_revision: selected.cost.exit_fee_revision,
        funding_receipt: selected.cost.funding_receipt.clone(),
        tier_revision: margin.tier_revision,
        tier_receipt: margin.tier_source_ref.clone(),
        entry_tier_id: margin.entry_tier_id,
        mark_tier_id: margin.mark_tier_id,
        stressed_mark_tier_id: stress.mark_tier_id,
        no_positive_long_boundary: margin.boundary == LiquidationBoundary::NoPositiveLong,
        liquidation_distance: selected.liquidation_distance,
        required_liquidation_buffer: report.required_liquidation_buffer,
    })
}

pub(crate) fn reconcile_opening(
    gate: &PositionGateState,
    ledger: &Ledger,
    now: u64,
) -> Result<OpeningFinalization, Error> {
    let entry = &gate.entry;
    ledger.verify_prefix(&entry.ledger_pin)?;
    if now < entry.candidate.decision_ms || now < ledger.last_available_ms() {
        return Err(Error::InvalidPositionGate);
    }
    let from = usize::try_from(entry.ledger_pin.rows).map_err(|_| Error::LimitsIntegrity)?;
    let mut result = OpeningFinalization {
        intent_id: entry.intent_id.clone(),
        quantity: Decimal::ZERO,
        first_fill_ms: None,
        last_fill_ms: None,
        fill_count: 0,
    };
    let mut sealed = false;
    for record in ledger.entries().get(from..).ok_or(Error::LimitsIntegrity)? {
        match &record.row.event {
            LedgerEvent::OpenFill {
                position_epoch,
                intent_id,
                side,
                quantity,
                effective_at_ms,
                ..
            } if !sealed
                && *position_epoch == entry.epoch
                && intent_id == &entry.intent_id
                && *side == entry.candidate.side
                && *effective_at_ms >= entry.candidate.decision_ms
                && *effective_at_ms < entry.candidate.deadline_ms =>
            {
                result.quantity = add(result.quantity, *quantity)?;
                if result.quantity > entry.quantity {
                    return Err(Error::InvalidPositionGate);
                }
                result.first_fill_ms.get_or_insert(*effective_at_ms);
                result.last_fill_ms = Some(*effective_at_ms);
                result.fill_count += 1;
            }
            LedgerEvent::FinishOpening {
                position_epoch,
                intent_id,
                ..
            } if !sealed
                && *position_epoch == entry.epoch
                && intent_id == &entry.intent_id
                && result.quantity > Decimal::ZERO =>
            {
                sealed = true;
            }
            LedgerEvent::Mark { position_epoch, .. }
            | LedgerEvent::SettleFunding { position_epoch, .. }
            | LedgerEvent::CorrectFee { position_epoch, .. }
                if *position_epoch == entry.epoch && result.quantity > Decimal::ZERO => {}
            _ => return Err(Error::InvalidPositionGate),
        }
    }
    if result.quantity.is_zero() {
        if !flat(ledger) || ledger.pin() != entry.ledger_pin {
            return Err(Error::InvalidPositionGate);
        }
    } else if !sealed
        || ledger.view().opening
        || ledger.view().position_epoch != Some(entry.epoch)
        || ledger.view().side != Some(entry.candidate.side)
        || ledger.view().open_quantity != result.quantity
    {
        return Err(Error::InvalidPositionGate);
    }
    Ok(result)
}

fn hash_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn receipt_valid(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512
}

fn valid_pin(pin: &LedgerPin) -> bool {
    hash_valid(&pin.journal_sha256)
}

fn valid_entry(
    spec: &LimitSpec,
    state: &LimitState,
    intent: &EntryIntent,
    now: u64,
) -> Result<bool, Error> {
    let c = &intent.candidate;
    let last_epoch = state.position_gate.as_ref().map_or(0, |g| g.last_epoch);
    let Some(value) = state
        .last_valuation
        .as_ref()
        .and_then(|v| v.derived.as_ref())
    else {
        return Ok(false);
    };
    let candidate_valid = c.symbol == spec.ledger.symbol
        && c.decision_ms == now
        && c.signal_ms <= now
        && c.signal_ms.checked_add(2000) == Some(c.deadline_ms)
        && now < c.deadline_ms
        && c.atr > Decimal::ZERO
        && c.tick > Decimal::ZERO
        && c.reference > Decimal::ZERO
        && c.mark > Decimal::ZERO
        && c.action_id > 0
        && receipt_valid(&c.bar_receipt)
        && receipt_valid(&c.reference_receipt)
        && receipt_valid(&c.mark_receipt)
        && c.signal_ms > 0
        && c.signal_ms.is_multiple_of(3_600_000)
        && c.reference_effective_ms > 0
        && c.reference_effective_ms <= c.reference_available_ms
        && c.reference_available_ms <= now
        && now - c.reference_effective_ms <= spec.max_valuation_age_ms
        && c.mark_effective_ms > 0
        && c.mark_effective_ms <= c.mark_available_ms
        && c.mark_available_ms <= now
        && now - c.mark_effective_ms <= spec.max_valuation_age_ms
        && stop_level(c.reference, c.atr, c.tick, c.side)? == Some(c.stop)
        && match c.side {
            PositionSide::Long => c.mark > c.stop,
            PositionSide::Short => c.mark < c.stop,
        };
    let gate_valid = state
        .position_gate
        .as_ref()
        .map_or(intent.ledger_pin.rows == 0, |g| {
            g.phase == PositionGatePhase::Flat
                && g.ledger_pin == intent.ledger_pin
                && c.signal_ms > g.entry.candidate.signal_ms
                && c.signal_ms > g.reentry_after_ms
        });
    let budget = multiply(
        intent.conservative_equity.min(intent.day_start_equity),
        Decimal::new(25, 4),
    )?;
    Ok(candidate_valid
        && gate_valid
        && last_epoch.checked_add(1) == Some(intent.epoch)
        && intent.intent_id == identifier(c, intent.epoch)
        && value.quantity.is_zero()
        && value.wallet == intent.conservative_equity
        && value.free_balance == intent.free_balance
        && state.current_equity == Some(intent.conservative_equity)
        && state.day.baseline == Some(intent.day_start_equity)
        && intent.quantity > Decimal::ZERO
        && intent.loss_budget == budget
        && intent.loss > Decimal::ZERO
        && intent.loss <= budget
        && intent.entry_bad > Decimal::ZERO
        && intent.exit_bad > Decimal::ZERO
        && intent.initial_margin == multiply(intent.entry_bad, intent.quantity)?
        && intent.initial_margin <= intent.conservative_equity
        && intent.opening_fee >= Decimal::ZERO
        && intent.close_reserve >= Decimal::ZERO
        && intent.funding_reserve >= Decimal::ZERO
        && intent.required_free_reserve
            == multiply(intent.conservative_equity, Decimal::new(2, 1))?
        && intent.free_after_reservations
            == sub(
                sub(
                    sub(
                        sub(intent.free_balance, intent.initial_margin)?,
                        intent.opening_fee,
                    )?,
                    intent.close_reserve,
                )?,
                intent.funding_reserve,
            )?
        && intent.free_after_reservations >= intent.required_free_reserve
        && receipt_valid(&intent.book_receipt)
        && receipt_valid(&intent.spec_receipt)
        && receipt_valid(&intent.funding_receipt)
        && intent.book_effective_ms > 0
        && intent.book_effective_ms <= intent.book_available_ms
        && intent.book_available_ms <= now
        && now - intent.book_effective_ms <= spec.max_valuation_age_ms
        && intent.fee_revision > 0
        && intent.exit_fee_revision > 0
        && intent.tier_revision > 0
        && receipt_valid(&intent.tier_receipt)
        && intent.entry_tier_id > 0
        && intent.mark_tier_id > 0
        && intent.stressed_mark_tier_id > 0
        && intent.required_liquidation_buffer
            == multiply(c.atr, Decimal::TWO)?.max(multiply(c.reference, Decimal::new(2, 2))?)
        && if intent.no_positive_long_boundary {
            c.side == PositionSide::Long && intent.liquidation_distance.is_none()
        } else {
            intent
                .liquidation_distance
                .is_some_and(|distance| distance > intent.required_liquidation_buffer)
        }
        && hash_valid(&intent.spec_sha256)
        && hash_valid(&intent.sizing_sha256))
}

pub(crate) fn advance_gate(
    spec: &LimitSpec,
    state: &mut LimitState,
    obs: &LimitObservation,
    history: &[LimitEntry],
) -> Result<(), Error> {
    let now = obs.decision_ms;
    let pin = obs
        .checked_ledger_pin
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?;
    if obs.valuation.is_some()
        || !obs.reconciled
        || !valid_pin(pin)
        || now < spec.start_ms
        || state.last_decision_ms.is_some_and(|last| now < last)
        || pin.rows < state.last_ledger_pin.rows
        || (pin.rows == state.last_ledger_pin.rows && pin != &state.last_ledger_pin)
    {
        return Err(Error::InvalidPositionGate);
    }
    match obs
        .position_event
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?
    {
        PositionGateEvent::Admit(intent) => {
            if state.last_decision_ms != Some(now)
                || !state.financial_ready()
                || pin != &state.last_ledger_pin
                || pin != &intent.ledger_pin
                || !history.last().is_some_and(|entry| {
                    let prior = &entry.row.observation;
                    prior.reconciled
                        && prior.checked_ledger_pin.as_ref() == Some(pin)
                        && prior
                            .valuation
                            .as_ref()
                            .is_some_and(|v| v.derived.is_some())
                })
                || history.iter().any(|e| {
                    e.row
                        .observation
                        .valuation
                        .as_ref()
                        .is_some_and(|v| v.derived.is_none())
                })
                || !valid_entry(spec, state, intent, now)?
            {
                return Err(Error::InvalidPositionGate);
            }
            let last_epoch = intent.epoch - 1;
            let reentry_after_ms = state
                .position_gate
                .as_ref()
                .map_or(0, |g| g.reentry_after_ms);
            state.position_gate = Some(PositionGateState {
                phase: PositionGatePhase::EntryPending,
                entry: (**intent).clone(),
                last_epoch,
                remaining: Decimal::ZERO,
                first_fill_ms: None,
                reentry_after_ms,
                ledger_pin: pin.clone(),
                reduction: None,
            });
        }
        PositionGateEvent::FinalizeOpening(f) => {
            let g = state
                .position_gate
                .as_mut()
                .ok_or(Error::InvalidPositionGate)?;
            if g.phase != PositionGatePhase::EntryPending
                || f.intent_id != g.entry.intent_id
                || f.quantity < Decimal::ZERO
                || f.quantity > g.entry.quantity
                || now < g.entry.candidate.decision_ms
            {
                return Err(Error::InvalidPositionGate);
            }
            if f.quantity.is_zero() {
                if f.fill_count != 0
                    || f.first_fill_ms.is_some()
                    || f.last_fill_ms.is_some()
                    || pin != &g.entry.ledger_pin
                {
                    return Err(Error::InvalidPositionGate);
                }
                g.phase = PositionGatePhase::Flat;
                g.reentry_after_ms = now;
            } else {
                let (Some(first), Some(last)) = (f.first_fill_ms, f.last_fill_ms) else {
                    return Err(Error::InvalidPositionGate);
                };
                if f.fill_count == 0
                    || first < g.entry.candidate.decision_ms
                    || last < first
                    || last >= g.entry.candidate.deadline_ms
                    || last > now
                    || pin.rows <= g.entry.ledger_pin.rows
                {
                    return Err(Error::InvalidPositionGate);
                }
                g.phase = PositionGatePhase::Open;
                g.last_epoch = g.entry.epoch;
                g.first_fill_ms = Some(first);
            }
            g.remaining = f.quantity;
            g.ledger_pin = pin.clone();
        }
        PositionGateEvent::AssessReduction(assessment) => {
            super::advance_reduction(spec, state, pin, now, assessment)?;
        }
        PositionGateEvent::FinalizeReduction(finalization) => {
            super::advance_reduction_finalization(state, pin, now, finalization)?;
        }
    }
    // A gate transition never substitutes for the next reconciled valuation.
    state.last_ledger_pin = pin.clone();
    state.last_decision_ms = Some(now);
    state.current_equity = None;
    state.technical = Some(LimitTechnical::AwaitingReconciliation);
    Ok(())
}
