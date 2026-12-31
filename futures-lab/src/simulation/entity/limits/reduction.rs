use super::{
    ExitValuationMarket, LimitHalt, LimitSpec, LimitState, PositionGatePhase, PositionGateState,
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        ledger::{Ledger, LedgerEvent, LedgerMark, LedgerPin, PositionSide},
        lot_cost::{CostProfile, DepthInput, add, depth, sub},
        margin::{self, LiquidationBoundary, MarginMode, MarginRequest, MarginStatus},
        protection::{HOLD_MS, channel_crossed, stop_crossed},
        trend::{TrendDisposition, TrendExposure, TrendReport},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReductionReason {
    Liquidation,
    Emergency,
    FinancialLimit,
    Stop,
    HoldingLimit,
    Channel,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionMark {
    pub mark: LedgerMark,
    pub mark_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionMargin {
    pub status: MarginStatus,
    pub boundary: LiquidationBoundary,
    pub tier_revision: u64,
    pub fee_revision: u64,
    pub tier_receipt: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionChannel {
    pub effective_ms: u64,
    pub available_ms: u64,
    pub receipt: String,
    pub close: Decimal,
    pub low: Option<Decimal>,
    pub high: Option<Decimal>,
    pub conflict: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionIntent {
    pub intent_id: String,
    pub entry_id: String,
    pub epoch: u64,
    pub attempt: u64,
    pub side: PositionSide,
    pub decision_ms: u64,
    pub remaining_before: Decimal,
    pub quantity: Decimal,
    pub reduce_only: bool,
    pub reasons: Vec<ReductionReason>,
    pub ledger_pin: LedgerPin,
    pub book_receipt: String,
    pub book_sha256: String,
    pub book_effective_ms: u64,
    pub book_available_ms: u64,
    pub spec_receipt: String,
    pub spec_sha256: String,
    pub best_price: Decimal,
    pub limit_price: Decimal,
    pub scenario_price: Decimal,
    pub visible_depth: Decimal,
    pub market_max_quantity: Decimal,
    pub min_quantity: Decimal,
    pub quantity_step: Decimal,
    pub tick: Decimal,
    pub adverse_fraction: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionAssessment {
    pub epoch: u64,
    pub remaining: Decimal,
    pub mark: Option<ReductionMark>,
    pub margin: Option<ReductionMargin>,
    pub channel: Option<ReductionChannel>,
    pub reasons: Vec<ReductionReason>,
    pub intent: Option<Box<ReductionIntent>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionFinalization {
    pub intent_id: String,
    pub closed_quantity: Decimal,
    pub remaining: Decimal,
    pub fill_count: u64,
    pub first_fill_ms: Option<u64>,
    pub last_fill_ms: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReductionState {
    pub reasons: Vec<ReductionReason>,
    pub last_channel_ms: u64,
    pub last_attempt: Option<ReductionIntent>,
    pub last_finalized_ms: Option<u64>,
    pub consecutive_no_fill: u64,
    pub alert_latched: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReductionDenial {
    NoPosition,
    StorageUnavailable,
    UntrackedLedger,
    NoTrigger,
    Pending,
    QuoteUnavailable,
    AwaitFreshQuote,
    JournalConflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", content = "result", rename_all = "snake_case")]
pub enum ReductionDecision {
    Admitted(Box<ReductionIntent>),
    Waiting {
        reason: ReductionDenial,
        reasons: Vec<ReductionReason>,
    },
}

fn receipt(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512
}

fn hash_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cash_only(event: &LedgerEvent, epoch: u64) -> bool {
    match event {
        LedgerEvent::Mark { position_epoch, .. } => *position_epoch == epoch,
        LedgerEvent::CorrectFee { position_epoch, .. }
        | LedgerEvent::SettleFunding { position_epoch, .. } => {
            *position_epoch > 0 && *position_epoch <= epoch
        }
        _ => false,
    }
}

pub(crate) fn verified_open(gate: &PositionGateState, ledger: &Ledger, now: u64) -> bool {
    if ledger.verify_prefix(&gate.ledger_pin).is_err() {
        return false;
    }
    if gate.phase == PositionGatePhase::ExitPending {
        return gate
            .reduction
            .as_ref()
            .and_then(|r| r.last_attempt.as_ref())
            .is_some_and(|intent| {
                reconcile_reduction(gate, ledger, &intent.intent_id, now)
                    .is_ok_and(|f| f.remaining > Decimal::ZERO)
            });
    }
    let v = ledger.view();
    !v.opening
        && v.position_epoch == Some(gate.entry.epoch)
        && v.side == Some(gate.entry.candidate.side)
        && gate.remaining > Decimal::ZERO
        && v.open_quantity == gate.remaining
        && usize::try_from(gate.ledger_pin.rows)
            .ok()
            .and_then(|from| ledger.entries().get(from..))
            .is_some_and(|rows| {
                rows.iter()
                    .all(|r| cash_only(&r.row.event, gate.entry.epoch))
            })
}

fn current_mark(
    spec: &LimitSpec,
    gate: &PositionGateState,
    ledger: &Ledger,
    now: u64,
) -> Option<ReductionMark> {
    let mark = ledger.view().mark.as_ref()?;
    if mark.effective_at_ms < gate.first_fill_ms?
        || mark.effective_at_ms > mark.available_at_ms
        || mark.available_at_ms > now
        || now - mark.effective_at_ms > spec.max_valuation_age_ms
        || mark.price <= Decimal::ZERO
    {
        return None;
    }
    ledger
        .entries()
        .iter()
        .rev()
        .find_map(|r| match &r.row.event {
            LedgerEvent::Mark {
                position_epoch,
                mark_id,
                price,
                effective_at_ms,
                available_at_ms,
            } if *position_epoch == gate.entry.epoch
                && *price == mark.price
                && *effective_at_ms == mark.effective_at_ms
                && *available_at_ms == mark.available_at_ms =>
            {
                Some(ReductionMark {
                    mark: mark.clone(),
                    mark_id: mark_id.clone(),
                })
            }
            _ => None,
        })
}

fn current_margin(
    spec: &LimitSpec,
    ledger: &Ledger,
    now: u64,
    market: Option<ExitValuationMarket<'_>>,
    mark: &Option<ReductionMark>,
) -> Option<ReductionMargin> {
    let market = market?;
    mark.as_ref()?;
    if !super::valuation::valid_spec(spec, now, market) {
        return None;
    }
    let report = margin::evaluate(MarginRequest {
        mode: MarginMode::IsolatedUta20250902,
        symbol: &spec.ledger.symbol,
        view: ledger.view(),
        terms: market.terms,
        leverage: Decimal::ONE,
        tick_size: market.spec.tick_size,
        last_price: None,
        as_of_ms: now,
        max_mark_age_ms: spec.max_valuation_age_ms,
    })
    .ok()?;
    Some(ReductionMargin {
        status: report.status,
        boundary: report.boundary,
        tier_revision: report.tier_revision,
        fee_revision: report.fee_revision,
        tier_receipt: report.tier_source_ref,
    })
}

fn channel_evidence(
    gate: &PositionGateState,
    now: u64,
    trend: Option<&TrendReport>,
) -> Option<ReductionChannel> {
    let t = trend?;
    let conflict = matches!(
        t.disposition,
        TrendDisposition::Conflict | TrendDisposition::ConflictBlocked
    );
    if t.symbol != gate.entry.candidate.symbol
        || t.availability_model != gate.entry.candidate.availability_model
        || t.model_version != "F1-001-trend-v1"
        || t.available_at_ms > t.decision_at_ms
        || t.decision_at_ms > now
        || t.effective_at_ms > t.available_at_ms
        || t.start_ms.checked_add(3_600_000) != Some(t.effective_at_ms)
        || t.close_price <= Decimal::ZERO
        || !receipt(&t.receipt)
    {
        return None;
    }
    if !conflict
        && (t.exposure != TrendExposure::Position
            || t.effective_at_ms <= gate.first_fill_ms?
            || gate
                .reduction
                .as_ref()
                .is_some_and(|s| t.effective_at_ms <= s.last_channel_ms)
            || matches!(
                t.disposition,
                TrendDisposition::Duplicate
                    | TrendDisposition::Late
                    | TrendDisposition::Unconfirmed
            ))
    {
        return None;
    }
    Some(ReductionChannel {
        effective_ms: t.effective_at_ms,
        available_ms: t.available_at_ms,
        receipt: t.receipt.clone(),
        close: t.close_price,
        low: t.exit_channel_low,
        high: t.exit_channel_high,
        conflict,
    })
}

fn reasons_at(
    state: &LimitState,
    gate: &PositionGateState,
    now: u64,
    a: &ReductionAssessment,
) -> Result<Vec<ReductionReason>, Error> {
    let mut reasons = gate
        .reduction
        .as_ref()
        .map_or_else(Vec::new, |s| s.reasons.clone());
    if !state.halt_reasons.is_empty() || state.day.loss_latched || state.week.loss_latched {
        reasons.push(ReductionReason::FinancialLimit);
    }
    if let Some(m) = &a.margin {
        if m.status == MarginStatus::Liquidation {
            reasons.push(ReductionReason::Liquidation);
        } else {
            let buffer_breached = match m.boundary {
                LiquidationBoundary::Positive { price, .. } => {
                    let distance = if gate.entry.candidate.side == PositionSide::Long {
                        sub(gate.entry.candidate.stop, price)?
                    } else {
                        sub(price, gate.entry.candidate.stop)?
                    };
                    distance <= gate.entry.required_liquidation_buffer
                }
                LiquidationBoundary::NoPositiveLong => {
                    gate.entry.candidate.side != PositionSide::Long
                }
                _ => true,
            };
            if m.status != MarginStatus::WithinModel || buffer_breached {
                reasons.push(ReductionReason::Emergency);
            }
        }
    }
    if a.mark.as_ref().is_some_and(|m| {
        stop_crossed(
            gate.entry.candidate.side,
            m.mark.price,
            gate.entry.candidate.stop,
        )
    }) {
        reasons.push(ReductionReason::Stop);
    }
    if now
        >= gate
            .first_fill_ms
            .ok_or(Error::InvalidPositionGate)?
            .checked_add(HOLD_MS)
            .ok_or(Error::Arithmetic)?
    {
        reasons.push(ReductionReason::HoldingLimit);
    }
    if let Some(c) = &a.channel {
        if c.conflict {
            reasons.push(ReductionReason::Emergency);
        } else if channel_crossed(gate.entry.candidate.side, c.close, c.low, c.high) {
            reasons.push(ReductionReason::Channel);
        }
    }
    reasons.sort_unstable();
    reasons.dedup();
    Ok(reasons)
}

fn reduction_id(gate: &PositionGateState, attempt: u64) -> String {
    format!("{}-reduce-{attempt}", gate.entry.intent_id)
}

fn quote_intent(
    spec: &LimitSpec,
    gate: &PositionGateState,
    ledger: &Ledger,
    now: u64,
    market: ExitValuationMarket<'_>,
    reasons: &[ReductionReason],
) -> Result<Option<ReductionIntent>, Error> {
    if !super::valuation::valid_market(spec, ledger, now, market) {
        return Ok(None);
    }
    let s = market.spec;
    let book = market.book;
    if s.max_market_qty <= Decimal::ZERO
        || s.min_qty <= Decimal::ZERO
        || s.max_market_qty < s.min_qty
        || s.max_market_qty.checked_rem(s.qty_step) != Some(Decimal::ZERO)
        || s.min_qty.checked_rem(s.qty_step) != Some(Decimal::ZERO)
    {
        return Ok(None);
    }
    let buy = gate.entry.candidate.side == PositionSide::Short;
    let levels = if buy { book.asks } else { book.bids };
    let best = levels[0].price;
    let adverse = match market.profile {
        CostProfile::Baseline => Decimal::new(5, 4),
        CostProfile::Stress => Decimal::new(15, 4),
    };
    let limit = Decimal::new(5, 3);
    let qty = gate.remaining.min(s.max_market_qty);
    let mut input = DepthInput {
        levels,
        buy,
        quantity: qty,
        anchor: best,
        shift: Decimal::ZERO,
        extra: adverse,
        limit,
        spec: s,
    };
    let first = depth(input)?;
    let qty = qty.min(first.available);
    if qty <= Decimal::ZERO || (qty < s.min_qty && qty != gate.remaining) {
        return Ok(None);
    }
    input = DepthInput {
        levels,
        buy,
        quantity: qty,
        anchor: best,
        shift: Decimal::ZERO,
        extra: adverse,
        limit,
        spec: s,
    };
    let Some(price) = depth(input)?.price else {
        return Ok(None);
    };
    let limit_price = multiply(
        best,
        if buy {
            add(Decimal::ONE, limit)?
        } else {
            sub(Decimal::ONE, limit)?
        },
    )?;
    let attempt = gate
        .reduction
        .as_ref()
        .and_then(|s| s.last_attempt.as_ref())
        .map_or(0, |i| i.attempt)
        .checked_add(1)
        .ok_or(Error::Arithmetic)?;
    let bytes = serde_json::to_vec(&(
        book.symbol,
        book.effective_at_ms,
        book.available_at_ms,
        book.receipt,
        book.bids,
        book.asks,
    ))
    .map_err(|_| Error::LimitsIntegrity)?;
    Ok(Some(ReductionIntent {
        intent_id: reduction_id(gate, attempt),
        entry_id: gate.entry.intent_id.clone(),
        epoch: gate.entry.epoch,
        attempt,
        side: gate.entry.candidate.side,
        decision_ms: now,
        remaining_before: gate.remaining,
        quantity: qty,
        reduce_only: true,
        reasons: reasons.to_vec(),
        ledger_pin: ledger.pin(),
        book_receipt: book.receipt.to_owned(),
        book_sha256: hex::encode(Sha256::digest(bytes)),
        book_effective_ms: book.effective_at_ms,
        book_available_ms: book.available_at_ms,
        spec_receipt: market.stamp.receipt.clone(),
        spec_sha256: market.stamp.raw_sha256.clone(),
        best_price: best,
        limit_price,
        scenario_price: price,
        visible_depth: first.available,
        market_max_quantity: s.max_market_qty,
        min_quantity: s.min_qty,
        quantity_step: s.qty_step,
        tick: s.tick_size,
        adverse_fraction: adverse,
    }))
}

fn next_quote(gate: &PositionGateState, effective: u64, available: u64, now: u64) -> bool {
    gate.reduction.as_ref().is_none_or(|s| {
        s.last_attempt.as_ref().is_none_or(|prior| {
            effective > prior.book_effective_ms && available >= prior.book_available_ms
        }) && s
            .last_finalized_ms
            .is_none_or(|finalized| available >= finalized && now >= finalized)
    })
}

pub(crate) fn build_assessment(
    spec: &LimitSpec,
    state: &LimitState,
    ledger: &Ledger,
    now: u64,
    market: Option<ExitValuationMarket<'_>>,
    trend: Option<&TrendReport>,
) -> Result<(Option<ReductionAssessment>, ReductionDecision), Error> {
    let gate = state
        .position_gate
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?;
    let mark = current_mark(spec, gate, ledger, now);
    let margin = current_margin(spec, ledger, now, market, &mark);
    let channel = channel_evidence(gate, now, trend);
    let mut a = ReductionAssessment {
        epoch: gate.entry.epoch,
        remaining: ledger.view().open_quantity,
        mark,
        margin,
        channel,
        reasons: vec![],
        intent: None,
    };
    a.reasons = reasons_at(state, gate, now, &a)?;
    let previous = gate
        .reduction
        .as_ref()
        .map_or(&[][..], |s| s.reasons.as_slice());
    let reason = if gate.phase == PositionGatePhase::ExitPending {
        ReductionDenial::Pending
    } else if a.reasons.is_empty() {
        ReductionDenial::NoTrigger
    } else if let Some(m) = market {
        if !next_quote(gate, m.book.effective_at_ms, m.book.available_at_ms, now) {
            ReductionDenial::AwaitFreshQuote
        } else if let Some(intent) = quote_intent(spec, gate, ledger, now, m, &a.reasons)? {
            a.intent = Some(Box::new(intent.clone()));
            return Ok((Some(a), ReductionDecision::Admitted(Box::new(intent))));
        } else {
            ReductionDenial::QuoteUnavailable
        }
    } else {
        ReductionDenial::QuoteUnavailable
    };
    let result = ReductionDecision::Waiting {
        reason,
        reasons: a.reasons.clone(),
    };
    let new_channel = a
        .channel
        .as_ref()
        .is_some_and(|c| !c.conflict || !state.halt_reasons.contains(&LimitHalt::TrendConflict));
    let new_liquidation = a
        .margin
        .as_ref()
        .is_some_and(|m| m.status == MarginStatus::Liquidation)
        && !state.halt_reasons.contains(&LimitHalt::ModeledLiquidation);
    Ok((
        (a.reasons != previous || new_channel || new_liquidation).then_some(a),
        result,
    ))
}

fn valid_intent(
    spec: &LimitSpec,
    gate: &PositionGateState,
    pin: &LedgerPin,
    now: u64,
    a: &ReductionAssessment,
    i: &ReductionIntent,
) -> Result<bool, Error> {
    let buy = gate.entry.candidate.side == PositionSide::Short;
    let limit = multiply(
        i.best_price,
        if buy {
            Decimal::new(1005, 3)
        } else {
            Decimal::new(995, 3)
        },
    )?;
    let attempt = gate
        .reduction
        .as_ref()
        .and_then(|s| s.last_attempt.as_ref())
        .map_or(0, |p| p.attempt)
        .checked_add(1);
    Ok(gate.phase == PositionGatePhase::Open
        && !a.reasons.is_empty()
        && i.reduce_only
        && i.entry_id == gate.entry.intent_id
        && i.epoch == gate.entry.epoch
        && Some(i.attempt) == attempt
        && i.intent_id == reduction_id(gate, i.attempt)
        && i.side == gate.entry.candidate.side
        && i.decision_ms == now
        && i.remaining_before == gate.remaining
        && &i.ledger_pin == pin
        && i.reasons == a.reasons
        && i.quantity > Decimal::ZERO
        && i.quantity
            == gate
                .remaining
                .min(i.visible_depth)
                .min(i.market_max_quantity)
        && i.min_quantity > Decimal::ZERO
        && i.market_max_quantity >= i.min_quantity
        && (i.quantity >= i.min_quantity || i.quantity == gate.remaining)
        && i.quantity_step > Decimal::ZERO
        && i.quantity.checked_rem(i.quantity_step) == Some(Decimal::ZERO)
        && i.tick > Decimal::ZERO
        && i.scenario_price > Decimal::ZERO
        && i.best_price > Decimal::ZERO
        && i.scenario_price.checked_rem(i.tick) == Some(Decimal::ZERO)
        && i.best_price.checked_rem(i.tick) == Some(Decimal::ZERO)
        && i.market_max_quantity.checked_rem(i.quantity_step) == Some(Decimal::ZERO)
        && i.min_quantity.checked_rem(i.quantity_step) == Some(Decimal::ZERO)
        && i.visible_depth.checked_rem(i.quantity_step) == Some(Decimal::ZERO)
        && i.limit_price == limit
        && if buy {
            i.scenario_price >= i.best_price && i.scenario_price <= limit
        } else {
            i.scenario_price <= i.best_price && i.scenario_price >= limit
        }
        && [Decimal::new(5, 4), Decimal::new(15, 4)].contains(&i.adverse_fraction)
        && i.book_effective_ms > 0
        && i.book_effective_ms <= i.book_available_ms
        && i.book_available_ms <= now
        && now - i.book_effective_ms <= spec.max_valuation_age_ms
        && next_quote(gate, i.book_effective_ms, i.book_available_ms, now)
        && receipt(&i.book_receipt)
        && receipt(&i.spec_receipt)
        && hash_valid(&i.book_sha256)
        && hash_valid(&i.spec_sha256))
}

pub(crate) fn advance_reduction(
    spec: &LimitSpec,
    state: &mut LimitState,
    pin: &LedgerPin,
    now: u64,
    a: &ReductionAssessment,
) -> Result<(), Error> {
    let gate = state
        .position_gate
        .as_ref()
        .ok_or(Error::InvalidPositionGate)?;
    if !matches!(
        gate.phase,
        PositionGatePhase::Open | PositionGatePhase::ExitPending
    ) || a.remaining > gate.remaining
        || (gate.phase == PositionGatePhase::Open && a.remaining != gate.remaining)
        || a.epoch != gate.entry.epoch
        || a.remaining <= Decimal::ZERO
        || pin.rows < gate.ledger_pin.rows
        || (pin.rows == gate.ledger_pin.rows && pin != &gate.ledger_pin)
    {
        return Err(Error::InvalidPositionGate);
    }
    if let Some(m) = &a.mark
        && (m.mark.price <= Decimal::ZERO
            || m.mark.effective_at_ms < gate.first_fill_ms.ok_or(Error::InvalidPositionGate)?
            || m.mark.effective_at_ms > m.mark.available_at_ms
            || m.mark.available_at_ms > now
            || now - m.mark.effective_at_ms > spec.max_valuation_age_ms
            || !receipt(&m.mark_id))
    {
        return Err(Error::InvalidPositionGate);
    }
    if let Some(m) = &a.margin
        && (a.mark.is_none()
            || m.tier_revision == 0
            || m.fee_revision == 0
            || !receipt(&m.tier_receipt))
    {
        return Err(Error::InvalidPositionGate);
    }
    if let Some(c) = &a.channel
        && (c.effective_ms > c.available_ms
            || c.available_ms > now
            || !receipt(&c.receipt)
            || c.close <= Decimal::ZERO
            || (!c.conflict
                && (c.effective_ms <= gate.first_fill_ms.ok_or(Error::InvalidPositionGate)?
                    || gate
                        .reduction
                        .as_ref()
                        .is_some_and(|r| c.effective_ms <= r.last_channel_ms))))
    {
        return Err(Error::InvalidPositionGate);
    }
    if a.reasons != reasons_at(state, gate, now, a)? {
        return Err(Error::InvalidPositionGate);
    }
    if let Some(i) = &a.intent
        && !valid_intent(spec, gate, pin, now, a, i)?
    {
        return Err(Error::InvalidPositionGate);
    }
    if a.margin
        .as_ref()
        .is_some_and(|m| m.status == MarginStatus::Liquidation)
        && !state.halt_reasons.contains(&LimitHalt::ModeledLiquidation)
    {
        state.halt_reasons.push(LimitHalt::ModeledLiquidation);
    }
    if a.channel.as_ref().is_some_and(|c| c.conflict)
        && !state.halt_reasons.contains(&LimitHalt::TrendConflict)
    {
        state.halt_reasons.push(LimitHalt::TrendConflict);
    }
    let gate = state
        .position_gate
        .as_mut()
        .ok_or(Error::InvalidPositionGate)?;
    let r = gate.reduction.get_or_insert(ReductionState {
        reasons: vec![],
        last_channel_ms: 0,
        last_attempt: None,
        last_finalized_ms: None,
        consecutive_no_fill: 0,
        alert_latched: false,
    });
    r.reasons = a.reasons.clone();
    if let Some(c) = &a.channel {
        r.last_channel_ms = r.last_channel_ms.max(c.effective_ms);
    }
    if let Some(i) = &a.intent {
        r.last_attempt = Some((**i).clone());
        gate.phase = PositionGatePhase::ExitPending;
    }
    gate.ledger_pin = pin.clone();
    Ok(())
}

pub(crate) fn reconcile_reduction(
    gate: &PositionGateState,
    ledger: &Ledger,
    intent_id: &str,
    now: u64,
) -> Result<ReductionFinalization, Error> {
    let i = gate
        .reduction
        .as_ref()
        .and_then(|s| s.last_attempt.as_ref())
        .ok_or(Error::InvalidPositionGate)?;
    if i.intent_id != intent_id || now < i.decision_ms || now < ledger.last_available_ms() {
        return Err(Error::InvalidPositionGate);
    }
    ledger.verify_prefix(&i.ledger_pin)?;
    let from = usize::try_from(i.ledger_pin.rows).map_err(|_| Error::LimitsIntegrity)?;
    let mut f = ReductionFinalization {
        intent_id: intent_id.to_owned(),
        closed_quantity: Decimal::ZERO,
        remaining: i.remaining_before,
        fill_count: 0,
        first_fill_ms: None,
        last_fill_ms: None,
    };
    for r in ledger.entries().get(from..).ok_or(Error::LimitsIntegrity)? {
        match &r.row.event {
            LedgerEvent::CloseFill {
                position_epoch,
                intent_id: id,
                quantity,
                price,
                effective_at_ms,
                ..
            } if *position_epoch == i.epoch
                && id == intent_id
                && *effective_at_ms >= i.decision_ms
                && quantity.checked_rem(i.quantity_step) == Some(Decimal::ZERO)
                && price.checked_rem(i.tick) == Some(Decimal::ZERO)
                && match i.side {
                    PositionSide::Long => *price >= i.limit_price,
                    PositionSide::Short => *price <= i.limit_price,
                } =>
            {
                f.closed_quantity = add(f.closed_quantity, *quantity)?;
                if f.closed_quantity > i.quantity {
                    return Err(Error::InvalidPositionGate);
                }
                f.fill_count += 1;
                f.first_fill_ms.get_or_insert(*effective_at_ms);
                f.last_fill_ms = Some(*effective_at_ms);
            }
            event if cash_only(event, i.epoch) => {}
            _ => return Err(Error::InvalidPositionGate),
        }
    }
    f.remaining = sub(i.remaining_before, f.closed_quantity)?;
    let v = ledger.view();
    if v.open_quantity != f.remaining
        || v.opening
        || if f.remaining.is_zero() {
            v.position_epoch.is_some() || v.side.is_some()
        } else {
            v.position_epoch != Some(i.epoch) || v.side != Some(i.side)
        }
    {
        return Err(Error::InvalidPositionGate);
    }
    Ok(f)
}

pub(crate) fn advance_reduction_finalization(
    state: &mut LimitState,
    pin: &LedgerPin,
    now: u64,
    f: &ReductionFinalization,
) -> Result<(), Error> {
    let gate = state
        .position_gate
        .as_mut()
        .ok_or(Error::InvalidPositionGate)?;
    let r = gate.reduction.as_mut().ok_or(Error::InvalidPositionGate)?;
    let i = r.last_attempt.as_ref().ok_or(Error::InvalidPositionGate)?;
    if gate.phase != PositionGatePhase::ExitPending
        || i.intent_id != f.intent_id
        || now < i.decision_ms
        || f.closed_quantity < Decimal::ZERO
        || f.closed_quantity > i.quantity
        || gate.remaining != i.remaining_before
        || f.closed_quantity.checked_rem(i.quantity_step) != Some(Decimal::ZERO)
        || f.remaining != sub(i.remaining_before, f.closed_quantity)?
        || pin.rows < i.ledger_pin.rows
        || (pin.rows == i.ledger_pin.rows && pin != &i.ledger_pin)
    {
        return Err(Error::InvalidPositionGate);
    }
    if f.closed_quantity.is_zero() {
        if f.fill_count != 0 || f.first_fill_ms.is_some() || f.last_fill_ms.is_some() {
            return Err(Error::InvalidPositionGate);
        }
        r.consecutive_no_fill = r
            .consecutive_no_fill
            .checked_add(1)
            .ok_or(Error::Arithmetic)?;
        r.alert_latched |= r.consecutive_no_fill >= 2;
    } else {
        let (Some(first), Some(last)) = (f.first_fill_ms, f.last_fill_ms) else {
            return Err(Error::InvalidPositionGate);
        };
        if f.fill_count == 0
            || first < i.decision_ms
            || last < first
            || last > now
            || pin.rows <= i.ledger_pin.rows
        {
            return Err(Error::InvalidPositionGate);
        }
        r.consecutive_no_fill = 0;
    }
    r.last_finalized_ms = Some(now);
    gate.remaining = f.remaining;
    gate.ledger_pin = pin.clone();
    gate.phase = if f.remaining.is_zero() {
        gate.reentry_after_ms = now;
        PositionGatePhase::Flat
    } else {
        PositionGatePhase::Open
    };
    Ok(())
}
