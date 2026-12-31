use super::{
    arithmetic::{add, allocate, mul, sub},
    funding::{self, INCLUDED_WINDOW_MS},
    model::{
        LedgerEntry, LedgerEvent, LedgerMark, LedgerPin, LedgerRow, LedgerSpec, LedgerView,
        PositionSide,
    },
};
use crate::Error;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_ENTRIES: usize = 16_384;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct FillKey {
    epoch: u64,
    intent: String,
    fill: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Key {
    Fill(FillKey),
    Finish(u64, String),
    Mark(u64, String),
    Correction(FillKey, String),
    Funding(u64),
}

#[derive(Clone)]
struct FeeVersion {
    original_ordinal: u64,
    notional: Decimal,
    fee: Decimal,
    revision: u64,
}

#[derive(Clone)]
struct Position {
    epoch: u64,
    intent: String,
    side: PositionSide,
    opening: bool,
    last_fill_effective_ms: u64,
    quantity: Decimal,
    entry_notional: Decimal,
    collateral: Decimal,
    reserve: Decimal,
    closed: Decimal,
    allocated_entry: Decimal,
    released_collateral: Decimal,
    collateral_base_closed: Decimal,
    released_reserve: Decimal,
    mark: Option<LedgerMark>,
}

#[derive(Clone)]
struct State {
    last_epoch: u64,
    last_available_ms: u64,
    last_fill_effective_ms: u64,
    wallet: Decimal,
    realized: Decimal,
    fees: Decimal,
    funding_net: Decimal,
    funding_applied: bool,
    funding_finalized_through_ms: u64,
    position: Option<Position>,
}

impl State {
    fn view(&self) -> Result<LedgerView, Error> {
        let mut view = LedgerView {
            wallet_balance: self.wallet,
            realized_pnl: self.realized,
            fees_paid: self.fees,
            collateral: Decimal::ZERO,
            close_reserve: Decimal::ZERO,
            free_balance: self.wallet,
            open_quantity: Decimal::ZERO,
            open_entry_notional: Decimal::ZERO,
            unrealized_pnl: Some(Decimal::ZERO),
            mark_equity: Some(self.wallet),
            position_epoch: None,
            side: None,
            opening: false,
            mark: None,
            funding_net: self.funding_net,
        };
        if let Some(position) = &self.position {
            view.collateral = sub(position.collateral, position.released_collateral)?;
            view.close_reserve = sub(position.reserve, position.released_reserve)?;
            view.free_balance = sub(sub(self.wallet, view.collateral)?, view.close_reserve)?;
            view.open_quantity = sub(position.quantity, position.closed)?;
            view.open_entry_notional = sub(position.entry_notional, position.allocated_entry)?;
            view.position_epoch = Some(position.epoch);
            view.side = Some(position.side);
            view.opening = position.opening;
            view.mark = position.mark.clone();
            view.unrealized_pnl = if let Some(mark) = &position.mark {
                let difference = sub(
                    mul(view.open_quantity, mark.price)?,
                    view.open_entry_notional,
                )?;
                Some(match position.side {
                    PositionSide::Long => difference,
                    PositionSide::Short => -difference,
                })
            } else {
                None
            };
            view.mark_equity = view
                .unrealized_pnl
                .map(|pnl| add(self.wallet, pnl))
                .transpose()?;
        }
        Ok(view)
    }
}

pub(crate) struct Ledger {
    spec: LedgerSpec,
    state: State,
    view: LedgerView,
    genesis: String,
    entries: Vec<LedgerEntry>,
    seen: HashMap<Key, usize>,
    fees: HashMap<FillKey, FeeVersion>,
}

pub(crate) enum Prepared {
    Duplicate(u64),
    New(Box<Change>),
}

pub(crate) struct Change {
    pub(crate) entry: LedgerEntry,
    state: State,
    key: Key,
    fee_update: Option<(FillKey, FeeVersion)>,
}

impl Ledger {
    pub(crate) fn new(mut spec: LedgerSpec) -> Result<Self, Error> {
        spec.initial_balance = spec.initial_balance.normalize();
        if !valid_id(&spec.run_id)
            || !valid_id(&spec.account_id)
            || !matches!(spec.symbol.as_str(), "BTCUSDT" | "ETHUSDT")
            || spec.initial_balance <= Decimal::ZERO
            || spec.initial_balance.scale() > 18
        {
            return Err(Error::InvalidLedger);
        }
        let bytes = serde_json::to_vec(&spec).map_err(|_| Error::LedgerIntegrity)?;
        let mut digest = Sha256::new();
        digest.update(b"futures-lab/ledger/genesis/v1\0");
        digest.update(bytes);
        let state = State {
            last_epoch: 0,
            last_available_ms: 0,
            last_fill_effective_ms: 0,
            wallet: spec.initial_balance,
            realized: Decimal::ZERO,
            fees: Decimal::ZERO,
            funding_net: Decimal::ZERO,
            funding_applied: false,
            funding_finalized_through_ms: 0,
            position: None,
        };
        let view = state.view()?;
        Ok(Self {
            spec,
            state,
            view,
            genesis: hex::encode(digest.finalize()),
            entries: Vec::new(),
            seen: HashMap::new(),
            fees: HashMap::new(),
        })
    }

    pub(crate) fn spec(&self) -> &LedgerSpec {
        &self.spec
    }
    pub(crate) fn view(&self) -> &LedgerView {
        &self.view
    }
    pub(crate) fn entries(&self) -> &[LedgerEntry] {
        &self.entries
    }
    pub(crate) fn last_available_ms(&self) -> u64 {
        self.state.last_available_ms
    }

    pub(crate) fn pin(&self) -> LedgerPin {
        LedgerPin {
            rows: self.entries.len() as u64,
            journal_sha256: self
                .entries
                .last()
                .map_or_else(|| self.genesis.clone(), |entry| entry.chain_sha256.clone()),
        }
    }

    pub(crate) fn verify_prefix(&self, pin: &LedgerPin) -> Result<(), Error> {
        let expected = if pin.rows == 0 {
            self.genesis.as_str()
        } else {
            let index = usize::try_from(pin.rows - 1).map_err(|_| Error::LedgerIntegrity)?;
            &self
                .entries
                .get(index)
                .ok_or(Error::LedgerIntegrity)?
                .chain_sha256
        };
        if expected != pin.journal_sha256 {
            return Err(Error::LedgerIntegrity);
        }
        Ok(())
    }

    pub(crate) fn prepare(&self, mut event: LedgerEvent) -> Result<Prepared, Error> {
        let (key, available) = normalize_event(&mut event)?;
        if let Some(index) = self.seen.get(&key) {
            let old = &self.entries[*index].row;
            return if old.event == event {
                Ok(Prepared::Duplicate(old.ordinal))
            } else {
                Err(Error::LedgerConflict)
            };
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::LedgerLimit);
        }
        if available < self.state.last_available_ms {
            return Err(Error::LedgerClock);
        }
        let ordinal = self.entries.len() as u64 + 1;
        let mut state = self.state.clone();
        let mut realized_delta = Decimal::ZERO;
        let mut fee_delta = Decimal::ZERO;
        let mut fee_update = None;
        let mut corrected_ordinal = None;
        let mut funding_result = None;
        match &event {
            LedgerEvent::OpenFill {
                position_epoch,
                intent_id,
                side,
                quantity,
                price,
                fee_rate,
                collateral,
                close_reserve,
                effective_at_ms,
                ..
            } => {
                if *effective_at_ms < state.last_fill_effective_ms
                    || *effective_at_ms <= state.funding_finalized_through_ms
                {
                    return Err(Error::LedgerClock);
                }
                state.last_fill_effective_ms = *effective_at_ms;
                let notional = mul(*quantity, *price)?;
                fee_delta = mul(notional, *fee_rate)?;
                if state.position.is_none() {
                    if state.last_epoch.checked_add(1) != Some(*position_epoch) {
                        return Err(Error::LedgerPosition);
                    }
                    state.last_epoch = *position_epoch;
                    state.position = Some(Position {
                        epoch: *position_epoch,
                        intent: intent_id.clone(),
                        side: *side,
                        opening: true,
                        last_fill_effective_ms: *effective_at_ms,
                        quantity: Decimal::ZERO,
                        entry_notional: Decimal::ZERO,
                        collateral: Decimal::ZERO,
                        reserve: Decimal::ZERO,
                        closed: Decimal::ZERO,
                        allocated_entry: Decimal::ZERO,
                        released_collateral: Decimal::ZERO,
                        collateral_base_closed: Decimal::ZERO,
                        released_reserve: Decimal::ZERO,
                        mark: None,
                    });
                }
                let position = state.position.as_mut().ok_or(Error::LedgerPosition)?;
                if !position.opening
                    || position.epoch != *position_epoch
                    || position.intent != *intent_id
                    || position.side != *side
                    || *effective_at_ms < position.last_fill_effective_ms
                {
                    return Err(Error::LedgerPosition);
                }
                position.quantity = add(position.quantity, *quantity)?;
                position.entry_notional = add(position.entry_notional, notional)?;
                position.collateral = add(position.collateral, *collateral)?;
                position.reserve = add(position.reserve, *close_reserve)?;
                position.last_fill_effective_ms = *effective_at_ms;
                position.mark = None;
                if let Key::Fill(fill) = &key {
                    fee_update = Some((
                        fill.clone(),
                        FeeVersion {
                            original_ordinal: ordinal,
                            notional,
                            fee: fee_delta,
                            revision: 1,
                        },
                    ));
                }
            }
            LedgerEvent::FinishOpening {
                position_epoch,
                intent_id,
                ..
            } => {
                let position = state.position.as_mut().ok_or(Error::LedgerPosition)?;
                if !position.opening
                    || position.epoch != *position_epoch
                    || position.intent != *intent_id
                {
                    return Err(Error::LedgerPosition);
                }
                position.opening = false;
            }
            LedgerEvent::CloseFill {
                position_epoch,
                quantity,
                price,
                fee_rate,
                effective_at_ms,
                intent_id,
                ..
            } => {
                if *effective_at_ms <= state.funding_finalized_through_ms {
                    return Err(Error::LedgerClock);
                }
                let position = state.position.as_mut().ok_or(Error::LedgerPosition)?;
                if position.opening
                    || position.epoch != *position_epoch
                    || position.intent == *intent_id
                    || *effective_at_ms < position.last_fill_effective_ms
                {
                    return Err(Error::LedgerPosition);
                }
                state.last_fill_effective_ms = *effective_at_ms;
                let closed = add(position.closed, *quantity)?;
                if closed > position.quantity {
                    return Err(Error::LedgerPosition);
                }
                let allocated = allocate(position.entry_notional, closed, position.quantity)?;
                let cost = sub(allocated, position.allocated_entry)?;
                let notional = mul(*quantity, *price)?;
                let difference = sub(notional, cost)?;
                realized_delta = match position.side {
                    PositionSide::Long => difference,
                    PositionSide::Short => -difference,
                };
                fee_delta = mul(notional, *fee_rate)?;
                position.closed = closed;
                position.allocated_entry = allocated;
                position.released_collateral = allocate(
                    position.collateral,
                    sub(closed, position.collateral_base_closed)?,
                    sub(position.quantity, position.collateral_base_closed)?,
                )?;
                position.released_reserve = allocate(position.reserve, closed, position.quantity)?;
                position.last_fill_effective_ms = *effective_at_ms;
                position.mark = None;
                if closed == position.quantity {
                    state.position = None;
                }
                if let Key::Fill(fill) = &key {
                    fee_update = Some((
                        fill.clone(),
                        FeeVersion {
                            original_ordinal: ordinal,
                            notional,
                            fee: fee_delta,
                            revision: 1,
                        },
                    ));
                }
            }
            LedgerEvent::Mark {
                position_epoch,
                price,
                effective_at_ms,
                available_at_ms,
                ..
            } => {
                let position = state.position.as_mut().ok_or(Error::LedgerPosition)?;
                if position.epoch != *position_epoch
                    || *effective_at_ms < position.last_fill_effective_ms
                    || position
                        .mark
                        .as_ref()
                        .is_some_and(|mark| mark.effective_at_ms > *effective_at_ms)
                {
                    return Err(Error::LedgerPosition);
                }
                position.mark = Some(LedgerMark {
                    price: *price,
                    effective_at_ms: *effective_at_ms,
                    available_at_ms: *available_at_ms,
                });
            }
            LedgerEvent::SettleFunding {
                position_epoch,
                symbol,
                settled,
                mark,
                fills_complete_through_ms,
                ..
            } => {
                if symbol != &self.spec.symbol {
                    return Err(Error::LedgerFunding);
                }
                let mut allocation = funding::settlement_allocation(
                    &self.entries,
                    *position_epoch,
                    settled.settlement_ms,
                    settled.settled_rate,
                    mark.price,
                )?;
                let same_epoch_margin = state
                    .position
                    .as_ref()
                    .is_some_and(|position| position.epoch == allocation.position_epoch);
                let current_collateral = if same_epoch_margin {
                    self.view.collateral
                } else {
                    Decimal::ZERO
                };
                funding::debit(&mut allocation, self.view.free_balance, current_collateral)?;
                if allocation.collateral_debit > Decimal::ZERO {
                    let position = state.position.as_mut().ok_or(Error::LedgerPosition)?;
                    position.collateral = sub(current_collateral, allocation.collateral_debit)?;
                    position.released_collateral = Decimal::ZERO;
                    position.collateral_base_closed = position.closed;
                }
                allocation.requires_margin_reassessment =
                    state.position.is_some() || allocation.uncovered_debit > Decimal::ZERO;
                state.funding_net = add(state.funding_net, allocation.cash_flow)?;
                state.funding_applied = true;
                state.funding_finalized_through_ms = state
                    .funding_finalized_through_ms
                    .max(*fills_complete_through_ms);
                funding_result = Some(allocation);
            }
            LedgerEvent::CorrectFee {
                expected_revision,
                corrected_fee_rate,
                ..
            } => {
                let Key::Correction(fill, _) = &key else {
                    return Err(Error::InvalidLedger);
                };
                let original = self.fees.get(fill).ok_or(Error::LedgerConflict)?;
                if original.revision != *expected_revision {
                    return Err(Error::LedgerConflict);
                }
                let fee = mul(original.notional, *corrected_fee_rate)?;
                fee_delta = sub(fee, original.fee)?;
                corrected_ordinal = Some(original.original_ordinal);
                fee_update = Some((
                    fill.clone(),
                    FeeVersion {
                        original_ordinal: original.original_ordinal,
                        notional: original.notional,
                        fee,
                        revision: original.revision.checked_add(1).ok_or(Error::Arithmetic)?,
                    },
                ));
            }
        }
        let funding_delta = funding_result
            .as_ref()
            .map_or(Decimal::ZERO, |allocation| allocation.cash_flow);
        let cash_delta = add(sub(realized_delta, fee_delta)?, funding_delta)?;
        state.wallet = add(state.wallet, cash_delta)?;
        state.realized = add(state.realized, realized_delta)?;
        state.fees = add(state.fees, fee_delta)?;
        state.last_available_ms = available;
        let view = state.view()?;
        if matches!(event, LedgerEvent::OpenFill { .. }) && view.free_balance < Decimal::ZERO {
            return Err(Error::LedgerFunds);
        }
        if state.wallet
            != add(
                sub(add(self.spec.initial_balance, state.realized)?, state.fees)?,
                state.funding_net,
            )?
        {
            return Err(Error::LedgerIntegrity);
        }
        let row = LedgerRow {
            version: if state.funding_applied { 2 } else { 1 },
            ordinal,
            event,
            cash_delta,
            realized_delta,
            fee_delta,
            corrected_ordinal,
            view,
            funding: funding_result,
        };
        let mut digest = Sha256::new();
        if row.version == 2 {
            digest.update(b"futures-lab/ledger/row/v2\0");
        } else {
            digest.update(b"futures-lab/ledger/row/v1\0");
        }
        digest.update(hex::decode(self.pin().journal_sha256).map_err(|_| Error::LedgerIntegrity)?);
        digest.update(serde_json::to_vec(&row).map_err(|_| Error::LedgerIntegrity)?);
        Ok(Prepared::New(Box::new(Change {
            entry: LedgerEntry {
                row,
                chain_sha256: hex::encode(digest.finalize()),
            },
            state,
            key,
            fee_update,
        })))
    }

    pub(crate) fn commit(&mut self, change: Change) {
        self.state = change.state;
        self.view = change.entry.row.view.clone();
        self.seen.insert(change.key, self.entries.len());
        if let Some((key, fee)) = change.fee_update {
            self.fees.insert(key, fee);
        }
        self.entries.push(change.entry);
    }

    pub(crate) fn restore(&mut self, entry: LedgerEntry) -> Result<(), Error> {
        let Prepared::New(change) = self
            .prepare(entry.row.event.clone())
            .map_err(|_| Error::LedgerIntegrity)?
        else {
            return Err(Error::LedgerIntegrity);
        };
        if serde_json::to_vec(&change.entry).map_err(|_| Error::LedgerIntegrity)?
            != serde_json::to_vec(&entry).map_err(|_| Error::LedgerIntegrity)?
        {
            return Err(Error::LedgerIntegrity);
        }
        self.commit(*change);
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn fill_key(epoch: u64, intent: &str, fill: &str) -> Result<FillKey, Error> {
    if epoch == 0 || !valid_id(intent) || !valid_id(fill) {
        return Err(Error::InvalidLedger);
    }
    Ok(FillKey {
        epoch,
        intent: intent.into(),
        fill: fill.into(),
    })
}

fn positive(value: &mut Decimal, max_scale: u32, allow_zero: bool) -> Result<(), Error> {
    *value = value.normalize();
    if *value < Decimal::ZERO
        || (!allow_zero && *value == Decimal::ZERO)
        || value.scale() > max_scale
    {
        return Err(Error::InvalidLedger);
    }
    Ok(())
}

fn fill_values(
    quantity: &mut Decimal,
    price: &mut Decimal,
    fee_rate: &mut Decimal,
) -> Result<(), Error> {
    positive(quantity, 8, false)?;
    positive(price, 8, false)?;
    positive(fee_rate, 8, true)?;
    if *fee_rate > Decimal::ONE {
        return Err(Error::InvalidLedger);
    }
    Ok(())
}

fn event_time(effective: u64, available: u64) -> Result<(), Error> {
    if effective == 0 || available < effective {
        return Err(Error::LedgerClock);
    }
    Ok(())
}

fn normalize_event(event: &mut LedgerEvent) -> Result<(Key, u64), Error> {
    let (key, available) = match event {
        LedgerEvent::OpenFill {
            position_epoch,
            intent_id,
            fill_id,
            quantity,
            price,
            fee_rate,
            collateral,
            close_reserve,
            effective_at_ms,
            available_at_ms,
            ..
        } => {
            fill_values(quantity, price, fee_rate)?;
            positive(collateral, 18, false)?;
            positive(close_reserve, 18, true)?;
            event_time(*effective_at_ms, *available_at_ms)?;
            (
                Key::Fill(fill_key(*position_epoch, intent_id, fill_id)?),
                *available_at_ms,
            )
        }
        LedgerEvent::CloseFill {
            position_epoch,
            intent_id,
            fill_id,
            quantity,
            price,
            fee_rate,
            effective_at_ms,
            available_at_ms,
        } => {
            fill_values(quantity, price, fee_rate)?;
            event_time(*effective_at_ms, *available_at_ms)?;
            (
                Key::Fill(fill_key(*position_epoch, intent_id, fill_id)?),
                *available_at_ms,
            )
        }
        LedgerEvent::FinishOpening {
            position_epoch,
            intent_id,
            available_at_ms,
        } => {
            if *position_epoch == 0 || !valid_id(intent_id) {
                return Err(Error::InvalidLedger);
            }
            (
                Key::Finish(*position_epoch, intent_id.clone()),
                *available_at_ms,
            )
        }
        LedgerEvent::Mark {
            position_epoch,
            mark_id,
            price,
            effective_at_ms,
            available_at_ms,
        } => {
            if *position_epoch == 0 || !valid_id(mark_id) {
                return Err(Error::InvalidLedger);
            }
            positive(price, 8, false)?;
            event_time(*effective_at_ms, *available_at_ms)?;
            (
                Key::Mark(*position_epoch, mark_id.clone()),
                *available_at_ms,
            )
        }
        LedgerEvent::SettleFunding {
            position_epoch,
            symbol,
            settled,
            mark,
            fills_complete_through_ms,
            available_at_ms,
        } => {
            settled.settled_rate = settled.settled_rate.normalize();
            positive(&mut mark.price, 8, false).map_err(|_| Error::LedgerFunding)?;
            let upper = settled
                .settlement_ms
                .checked_add(INCLUDED_WINDOW_MS)
                .ok_or(Error::LedgerFunding)?;
            if *position_epoch == 0
                || !matches!(symbol.as_str(), "BTCUSDT" | "ETHUSDT")
                || settled.settlement_ms <= INCLUDED_WINDOW_MS
                || settled.settled_rate <= -Decimal::ONE
                || settled.settled_rate >= Decimal::ONE
                || !valid_id(&settled.receipt)
                || !valid_id(&mark.source_ref)
                || mark.effective_at_ms != settled.settlement_ms
                || settled.available_at_ms < settled.settlement_ms
                || mark.available_at_ms < mark.effective_at_ms
                || *available_at_ms < settled.available_at_ms
                || *available_at_ms < mark.available_at_ms
                || *fills_complete_through_ms < upper
                || *fills_complete_through_ms > *available_at_ms
            {
                return Err(Error::LedgerFunding);
            }
            (Key::Funding(settled.settlement_ms), *available_at_ms)
        }
        LedgerEvent::CorrectFee {
            position_epoch,
            intent_id,
            fill_id,
            correction_id,
            expected_revision,
            corrected_fee_rate,
            available_at_ms,
        } => {
            positive(corrected_fee_rate, 8, true)?;
            if *expected_revision == 0
                || *corrected_fee_rate > Decimal::ONE
                || !valid_id(correction_id)
            {
                return Err(Error::InvalidLedger);
            }
            (
                Key::Correction(
                    fill_key(*position_epoch, intent_id, fill_id)?,
                    correction_id.clone(),
                ),
                *available_at_ms,
            )
        }
    };
    if available == 0 {
        return Err(Error::LedgerClock);
    }
    Ok((key, available))
}
