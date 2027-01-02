use crate::{
    Error,
    simulation::entity::{
        dataset::DatasetAvailability,
        decimal_grid::{multiply, units},
        ledger::PositionSide,
        trend::{TrendDisposition, TrendExposure, TrendReport},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

const HOUR_MS: u64 = 3_600_000;
pub(crate) const HOLD_MS: u64 = 168 * HOUR_MS;
pub(crate) const ENTRY_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct PriceEvidence<'a> {
    pub symbol: &'a str,
    pub price: Decimal,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub receipt: &'a str,
}

#[derive(Clone, Copy)]
pub struct ProtectionObservation<'a> {
    pub now_ms: u64,
    pub bar: Option<&'a TrendReport>,
    pub best_ask: Option<PriceEvidence<'a>>,
    pub best_bid: Option<PriceEvidence<'a>>,
    pub mark: Option<PriceEvidence<'a>>,
    pub possible_liquidation: bool,
    pub emergency_reduction: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationKind {
    Opened,
    Cancelled,
    Reduced,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Reconciliation {
    pub signal_ms: u64,
    pub action_id: u64,
    pub kind: ReconciliationKind,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub remaining: Decimal,
}

pub enum ProtectionEvent<'a> {
    Observe(ProtectionObservation<'a>),
    Reconcile(Reconciliation),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    Liquidation,
    Emergency,
    Stop,
    HoldingLimit,
    Channel,
    EntryExpired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionAction {
    PrepareEntry,
    CancelEntry(ExitReason),
    Reduce(ExitReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionPhase {
    Flat,
    Pending,
    Cancelling,
    Open,
    Closing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionSkip {
    EntryExpired,
    ReferenceUnavailable,
    MarkUnavailable,
    NonpositiveStop,
    StopCrossed,
    ExposureBlocked,
    RiskBlocked,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct ProtectionReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub availability_model: DatasetAvailability,
    pub decision_at_ms: u64,
    pub phase: ProtectionPhase,
    pub action: Option<ProtectionAction>,
    pub action_id: Option<u64>,
    pub skip: Option<ProtectionSkip>,
    pub reasons: Vec<ExitReason>,
    pub signal_ms: Option<u64>,
    pub side: Option<PositionSide>,
    pub reference_price: Option<Decimal>,
    pub stop: Option<Decimal>,
    pub entry_deadline_ms: Option<u64>,
    pub first_fill_ms: Option<u64>,
    pub remaining: Decimal,
    pub mark_price: Option<Decimal>,
    pub mark_effective_at_ms: Option<u64>,
    pub mark_available_at_ms: Option<u64>,
    pub mark_receipt: Option<String>,
    pub reference_effective_at_ms: Option<u64>,
    pub reference_available_at_ms: Option<u64>,
    pub reference_receipt: Option<String>,
    pub entry_candidate: Option<PositionSide>,
    pub observed_bar_receipt: Option<String>,
    pub channel_bar_ms: Option<u64>,
    pub channel_high: Option<Decimal>,
    pub channel_low: Option<Decimal>,
    pub version_blocked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenCandidate {
    pub symbol: String,
    pub availability_model: DatasetAvailability,
    pub signal_ms: u64,
    pub decision_ms: u64,
    pub deadline_ms: u64,
    pub side: PositionSide,
    pub reference: Decimal,
    pub reference_effective_ms: u64,
    pub reference_available_ms: u64,
    pub reference_receipt: String,
    pub stop: Decimal,
    pub atr: Decimal,
    pub tick: Decimal,
    pub action_id: u64,
    pub bar_receipt: String,
    pub mark: Decimal,
    pub mark_effective_ms: u64,
    pub mark_available_ms: u64,
    pub mark_receipt: String,
}

#[derive(Clone)]
struct Entry {
    admission: FrozenCandidate,
    signal_ms: u64,
    decision_ms: u64,
    deadline_ms: u64,
    side: PositionSide,
    reference: Decimal,
    reference_effective: u64,
    reference_available: u64,
    reference_receipt: String,
    stop: Decimal,
    action_id: u64,
    cancellation: Option<(u64, u64)>,
    cancellation_reasons: Vec<ExitReason>,
}

#[derive(Clone)]
struct Position {
    entry: Entry,
    first_fill_ms: u64,
    last_fill_ms: u64,
    remaining: Decimal,
    closing: Option<(u64, u64)>,
    reasons: Vec<ExitReason>,
}

#[derive(Clone)]
enum Exposure {
    Flat,
    Pending(Entry),
    Position(Position),
}

#[derive(Clone)]
pub(crate) struct ProtectionState {
    symbol: String,
    availability: DatasetAvailability,
    tick: Decimal,
    max_price_age_ms: u64,
    exposure: Exposure,
    last_now: u64,
    last_action_id: u64,
    last_bar: u64,
    last_mark: Option<(u64, Decimal)>,
    last_reconciliation: Option<Reconciliation>,
    reentry_after: u64,
    version_blocked: bool,
}

fn price_is_fresh(price: PriceEvidence<'_>, at: u64, max_age: u64) -> bool {
    price.available_at_ms <= at && at - price.effective_at_ms <= max_age
}

pub(crate) fn stop_crossed(side: PositionSide, mark: Decimal, stop: Decimal) -> bool {
    match side {
        PositionSide::Long => mark <= stop,
        PositionSide::Short => mark >= stop,
    }
}

pub(crate) fn channel_crossed(
    side: PositionSide,
    close: Decimal,
    low: Option<Decimal>,
    high: Option<Decimal>,
) -> bool {
    match side {
        PositionSide::Long => low.is_some_and(|low| close < low),
        PositionSide::Short => high.is_some_and(|high| close > high),
    }
}

pub(crate) fn stop_level(
    reference: Decimal,
    a: Decimal,
    tick: Decimal,
    side: PositionSide,
) -> Result<Option<Decimal>, Error> {
    let distance = multiply(a, Decimal::TWO)?;
    let raw = match side {
        PositionSide::Long => {
            let v = reference.checked_sub(distance).ok_or(Error::Arithmetic)?;
            if v.checked_add(distance) != Some(reference)
                || reference.checked_sub(v) != Some(distance)
            {
                return Err(Error::Arithmetic);
            }
            v
        }
        PositionSide::Short => {
            let v = reference.checked_add(distance).ok_or(Error::Arithmetic)?;
            if v.checked_sub(distance) != Some(reference)
                || v.checked_sub(reference) != Some(distance)
            {
                return Err(Error::Arithmetic);
            }
            v
        }
    };
    if raw <= Decimal::ZERO {
        return Ok(None);
    }
    let count = units(raw, tick, side == PositionSide::Short)?;
    let rounded = multiply(count, tick)?;
    let distance = if side == PositionSide::Long {
        raw.checked_sub(rounded)
    } else {
        rounded.checked_sub(raw)
    }
    .ok_or(Error::Arithmetic)?;
    if distance < Decimal::ZERO || distance >= tick {
        return Err(Error::Arithmetic);
    }
    Ok((rounded > Decimal::ZERO).then_some(rounded))
}

impl ProtectionState {
    pub(crate) fn new(
        symbol: &str,
        availability: DatasetAvailability,
        tick: Decimal,
        max_price_age_ms: u64,
    ) -> Result<Self, Error> {
        if !matches!(symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        if tick <= Decimal::ZERO || max_price_age_ms == 0 {
            return Err(Error::InvalidProtection);
        }
        Ok(Self {
            symbol: symbol.to_owned(),
            availability,
            tick,
            max_price_age_ms,
            exposure: Exposure::Flat,
            last_now: 0,
            last_action_id: 0,
            last_bar: 0,
            last_mark: None,
            last_reconciliation: None,
            reentry_after: 0,
            version_blocked: false,
        })
    }

    pub(crate) fn admission_candidate(&self) -> Option<&FrozenCandidate> {
        match &self.exposure {
            Exposure::Pending(entry)
                if !self.version_blocked
                    && entry.cancellation.is_none()
                    && self.last_now == entry.decision_ms =>
            {
                Some(&entry.admission)
            }
            _ => None,
        }
    }

    pub(crate) fn apply(&mut self, event: ProtectionEvent<'_>) -> Result<ProtectionReport, Error> {
        let mut next = self.clone();
        let now = match &event {
            ProtectionEvent::Observe(o) => o.now_ms,
            ProtectionEvent::Reconcile(r) => r.available_at_ms,
        };
        if now == 0 || now < self.last_now {
            return Err(Error::TrendClock);
        }
        let mut report = ProtectionReport {
            model_version: "F1-001-protection-v1",
            symbol: self.symbol.clone(),
            availability_model: self.availability,
            decision_at_ms: now,
            phase: ProtectionPhase::Flat,
            action: None,
            action_id: None,
            skip: None,
            reasons: Vec::new(),
            signal_ms: None,
            side: None,
            reference_price: None,
            stop: None,
            entry_deadline_ms: None,
            first_fill_ms: None,
            remaining: Decimal::ZERO,
            mark_price: None,
            mark_effective_at_ms: None,
            mark_available_at_ms: None,
            mark_receipt: None,
            reference_effective_at_ms: None,
            reference_available_at_ms: None,
            reference_receipt: None,
            entry_candidate: None,
            observed_bar_receipt: None,
            channel_bar_ms: None,
            channel_high: None,
            channel_low: None,
            version_blocked: self.version_blocked,
        };
        match event {
            ProtectionEvent::Reconcile(r) => {
                if r.effective_at_ms == 0 || r.effective_at_ms > now || r.remaining < Decimal::ZERO
                {
                    return Err(Error::InvalidProtection);
                }
                if next.last_reconciliation != Some(r) {
                    match (&mut next.exposure, r.kind) {
                        (Exposure::Pending(entry), ReconciliationKind::Opened)
                            if r.signal_ms == entry.signal_ms
                                && r.action_id == entry.action_id
                                && r.remaining > Decimal::ZERO
                                && r.remaining <= Decimal::ONE
                                && r.effective_at_ms >= entry.decision_ms
                                && r.effective_at_ms < entry.deadline_ms
                                && entry
                                    .cancellation
                                    .is_none_or(|(cancel, _)| r.effective_at_ms < cancel) =>
                        {
                            r.effective_at_ms
                                .checked_add(HOLD_MS)
                                .ok_or(Error::Arithmetic)?;
                            let mut reasons = entry.cancellation_reasons.clone();
                            reasons.retain(|reason| *reason != ExitReason::EntryExpired);
                            if now >= r.effective_at_ms + HOLD_MS {
                                reasons.push(ExitReason::HoldingLimit);
                            }
                            reasons.sort_unstable();
                            reasons.dedup();
                            let closing = if let Some(reason) = reasons.first().copied() {
                                next.last_action_id = next
                                    .last_action_id
                                    .checked_add(1)
                                    .ok_or(Error::Arithmetic)?;
                                report.action = Some(ProtectionAction::Reduce(reason));
                                report.action_id = Some(next.last_action_id);
                                Some((now, next.last_action_id))
                            } else {
                                None
                            };
                            next.exposure = Exposure::Position(Position {
                                entry: entry.clone(),
                                first_fill_ms: r.effective_at_ms,
                                last_fill_ms: r.effective_at_ms,
                                remaining: r.remaining,
                                closing,
                                reasons,
                            });
                        }
                        (Exposure::Pending(entry), ReconciliationKind::Cancelled)
                            if r.signal_ms == entry.signal_ms
                                && r.remaining.is_zero()
                                && r.effective_at_ms >= entry.decision_ms
                                && entry
                                    .cancellation
                                    .map_or(r.action_id == entry.action_id, |(cancel, id)| {
                                        r.effective_at_ms >= cancel && r.action_id == id
                                    }) =>
                        {
                            next.exposure = Exposure::Flat;
                            next.reentry_after = now;
                        }
                        (Exposure::Position(position), ReconciliationKind::Reduced)
                            if r.signal_ms == position.entry.signal_ms
                                && position.closing.is_some_and(|(at, id)| {
                                    r.effective_at_ms >= at && r.action_id == id
                                })
                                && r.effective_at_ms >= position.last_fill_ms
                                && r.remaining <= position.remaining =>
                        {
                            if r.remaining.is_zero() {
                                next.exposure = Exposure::Flat;
                                next.reentry_after = now;
                            } else {
                                position.remaining = r.remaining;
                                position.last_fill_ms = r.effective_at_ms;
                                position.closing = None;
                            }
                        }
                        _ => return Err(Error::InvalidProtection),
                    }
                    next.last_reconciliation = Some(r);
                }
            }
            ProtectionEvent::Observe(o) => {
                for p in [o.best_bid, o.best_ask, o.mark].into_iter().flatten() {
                    if p.symbol != self.symbol
                        || p.price <= Decimal::ZERO
                        || p.effective_at_ms == 0
                        || p.effective_at_ms > p.available_at_ms
                        || p.available_at_ms > now
                        || p.receipt.trim().is_empty()
                        || p.receipt.len() > 512
                    {
                        return Err(Error::InvalidProtection);
                    }
                }
                let mark = o
                    .mark
                    .filter(|p| price_is_fresh(*p, now, self.max_price_age_ms));
                let mark = match mark {
                    Some(p) if next.last_mark.is_some_and(|(t, _)| p.effective_at_ms < t) => None,
                    Some(p)
                        if next
                            .last_mark
                            .is_some_and(|(t, v)| p.effective_at_ms == t && p.price != v) =>
                    {
                        return Err(Error::InvalidProtection);
                    }
                    Some(p) => {
                        next.last_mark = Some((p.effective_at_ms, p.price));
                        report.mark_price = Some(p.price);
                        report.mark_effective_at_ms = Some(p.effective_at_ms);
                        report.mark_available_at_ms = Some(p.available_at_ms);
                        report.mark_receipt = Some(p.receipt.to_owned());
                        Some(p)
                    }
                    None => None,
                };
                let mut new_bar = None;
                if let Some(b) = o.bar {
                    if b.symbol != self.symbol
                        || b.availability_model != self.availability
                        || b.model_version != "F1-001-trend-v1"
                        || b.decision_at_ms > now
                        || b.available_at_ms > b.decision_at_ms
                        || (b.disposition != TrendDisposition::Unconfirmed
                            && (b.start_ms.checked_add(HOUR_MS) != Some(b.effective_at_ms)
                                || b.effective_at_ms.checked_add(ENTRY_MS)
                                    != Some(b.entry_deadline_ms)))
                        || b.close_price <= Decimal::ZERO
                    {
                        return Err(Error::InvalidProtection);
                    }
                    if b.disposition == TrendDisposition::Conflict
                        || b.disposition == TrendDisposition::ConflictBlocked
                    {
                        next.version_blocked = true;
                    }
                    if b.effective_at_ms > next.last_bar
                        && !matches!(
                            b.disposition,
                            TrendDisposition::Duplicate
                                | TrendDisposition::Late
                                | TrendDisposition::Unconfirmed
                                | TrendDisposition::Conflict
                                | TrendDisposition::ConflictBlocked
                        )
                    {
                        if b.available_at_ms < b.effective_at_ms {
                            return Err(Error::InvalidProtection);
                        }
                        next.last_bar = b.effective_at_ms;
                        report.entry_candidate = b.candidate;
                        report.observed_bar_receipt = Some(b.receipt.clone());
                        new_bar = Some(b);
                    }
                }
                let mut reasons = Vec::new();
                if o.possible_liquidation {
                    reasons.push(ExitReason::Liquidation);
                    next.version_blocked = true;
                }
                if o.emergency_reduction {
                    reasons.push(ExitReason::Emergency);
                }
                match &mut next.exposure {
                    Exposure::Flat => {
                        if let Some(b) = new_bar.filter(|b| b.candidate.is_some()) {
                            let side = b.candidate.ok_or(Error::InvalidProtection)?;
                            let a = b
                                .average_true_range
                                .filter(|a| *a > Decimal::ZERO)
                                .ok_or(Error::InvalidProtection)?;
                            let reference = match side {
                                PositionSide::Long => o.best_ask,
                                PositionSide::Short => o.best_bid,
                            }
                            .filter(|p| {
                                price_is_fresh(*p, b.available_at_ms, self.max_price_age_ms)
                            });
                            if next.version_blocked || !reasons.is_empty() {
                                report.skip = Some(ProtectionSkip::RiskBlocked);
                            } else if b.effective_at_ms <= next.reentry_after
                                || b.exposure != TrendExposure::Flat
                                || b.disposition != TrendDisposition::Candidate
                            {
                                report.skip = Some(ProtectionSkip::ExposureBlocked);
                            } else if now >= b.entry_deadline_ms {
                                report.skip = Some(ProtectionSkip::EntryExpired);
                            } else if let Some(reference) = reference {
                                if let Some(stop) = stop_level(reference.price, a, self.tick, side)?
                                {
                                    if let Some(mark) = mark {
                                        if stop_crossed(side, mark.price, stop) {
                                            report.skip = Some(ProtectionSkip::StopCrossed);
                                        } else {
                                            next.last_action_id = next
                                                .last_action_id
                                                .checked_add(1)
                                                .ok_or(Error::Arithmetic)?;
                                            report.action_id = Some(next.last_action_id);
                                            next.exposure = Exposure::Pending(Entry {
                                                admission: FrozenCandidate {
                                                    symbol: self.symbol.clone(),
                                                    availability_model: self.availability,
                                                    signal_ms: b.effective_at_ms,
                                                    decision_ms: now,
                                                    deadline_ms: b.entry_deadline_ms,
                                                    side,
                                                    reference: reference.price,
                                                    reference_effective_ms: reference
                                                        .effective_at_ms,
                                                    reference_available_ms: reference
                                                        .available_at_ms,
                                                    reference_receipt: reference.receipt.to_owned(),
                                                    stop,
                                                    atr: a,
                                                    tick: self.tick,
                                                    action_id: next.last_action_id,
                                                    bar_receipt: b.receipt.clone(),
                                                    mark: mark.price,
                                                    mark_effective_ms: mark.effective_at_ms,
                                                    mark_available_ms: mark.available_at_ms,
                                                    mark_receipt: mark.receipt.to_owned(),
                                                },
                                                signal_ms: b.effective_at_ms,
                                                decision_ms: now,
                                                deadline_ms: b.entry_deadline_ms,
                                                side,
                                                reference: reference.price,
                                                reference_effective: reference.effective_at_ms,
                                                reference_available: reference.available_at_ms,
                                                reference_receipt: reference.receipt.to_owned(),
                                                stop,
                                                action_id: next.last_action_id,
                                                cancellation: None,
                                                cancellation_reasons: Vec::new(),
                                            });
                                            report.action = Some(ProtectionAction::PrepareEntry);
                                        }
                                    } else {
                                        report.skip = Some(ProtectionSkip::MarkUnavailable);
                                    }
                                } else {
                                    report.skip = Some(ProtectionSkip::NonpositiveStop);
                                }
                            } else {
                                report.skip = Some(ProtectionSkip::ReferenceUnavailable);
                            }
                        }
                    }
                    Exposure::Pending(entry) => {
                        if next.version_blocked && reasons.is_empty() {
                            reasons.push(ExitReason::Emergency);
                        }
                        if report.entry_candidate.is_some() {
                            report.skip = Some(ProtectionSkip::ExposureBlocked);
                        }
                        if mark.is_some_and(|p| stop_crossed(entry.side, p.price, entry.stop)) {
                            reasons.push(ExitReason::Stop);
                        }
                        if now >= entry.deadline_ms {
                            reasons.push(ExitReason::EntryExpired);
                        }
                        entry.cancellation_reasons.extend(reasons.iter().copied());
                        entry.cancellation_reasons.sort_unstable();
                        entry.cancellation_reasons.dedup();
                        reasons = entry.cancellation_reasons.clone();
                        if let Some(reason) = reasons.first().copied()
                            && entry.cancellation.is_none()
                        {
                            next.last_action_id = next
                                .last_action_id
                                .checked_add(1)
                                .ok_or(Error::Arithmetic)?;
                            entry.cancellation = Some((now, next.last_action_id));
                            report.action = Some(ProtectionAction::CancelEntry(reason));
                            report.action_id = Some(next.last_action_id);
                        }
                    }
                    Exposure::Position(p) => {
                        if report.entry_candidate.is_some() {
                            report.skip = Some(ProtectionSkip::ExposureBlocked);
                        }
                        if mark.is_some_and(|m| {
                            m.effective_at_ms >= p.first_fill_ms
                                && stop_crossed(p.entry.side, m.price, p.entry.stop)
                        }) {
                            reasons.push(ExitReason::Stop);
                        }
                        if now >= p.first_fill_ms + HOLD_MS {
                            reasons.push(ExitReason::HoldingLimit);
                        }
                        if let Some(b) = new_bar.filter(|b| b.effective_at_ms > p.first_fill_ms) {
                            report.channel_bar_ms = Some(b.effective_at_ms);
                            report.channel_high = b.exit_channel_high;
                            report.channel_low = b.exit_channel_low;
                            if channel_crossed(
                                p.entry.side,
                                b.close_price,
                                b.exit_channel_low,
                                b.exit_channel_high,
                            ) {
                                reasons.push(ExitReason::Channel);
                            }
                        }
                        p.reasons.extend(reasons.iter().copied());
                        p.reasons.sort_unstable();
                        p.reasons.dedup();
                        reasons = p.reasons.clone();
                        if let Some(reason) = reasons.first().copied()
                            && p.closing.is_none()
                        {
                            next.last_action_id = next
                                .last_action_id
                                .checked_add(1)
                                .ok_or(Error::Arithmetic)?;
                            p.closing = Some((now, next.last_action_id));
                            report.action = Some(ProtectionAction::Reduce(reason));
                            report.action_id = Some(next.last_action_id);
                        }
                    }
                }
                report.reasons = reasons;
            }
        }
        let entry = match &next.exposure {
            Exposure::Flat => None,
            Exposure::Pending(entry) => {
                report.phase = if entry.cancellation.is_some() {
                    ProtectionPhase::Cancelling
                } else {
                    ProtectionPhase::Pending
                };
                report.reasons = entry.cancellation_reasons.clone();
                Some(entry)
            }
            Exposure::Position(p) => {
                report.phase = if p.closing.is_some() {
                    ProtectionPhase::Closing
                } else {
                    ProtectionPhase::Open
                };
                report.first_fill_ms = Some(p.first_fill_ms);
                report.remaining = p.remaining;
                report.reasons = p.reasons.clone();
                Some(&p.entry)
            }
        };
        if let Some(entry) = entry {
            report.signal_ms = Some(entry.signal_ms);
            report.side = Some(entry.side);
            report.reference_price = Some(entry.reference);
            report.stop = Some(entry.stop);
            report.entry_deadline_ms = Some(entry.deadline_ms);
            report.reference_effective_at_ms = Some(entry.reference_effective);
            report.reference_available_at_ms = Some(entry.reference_available);
            report.reference_receipt = Some(entry.reference_receipt.clone());
        }
        report.version_blocked = next.version_blocked;
        next.last_now = now;
        *self = next;
        Ok(report)
    }
}
