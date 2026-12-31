use super::{ExitValuationEvidence, LedgerValuationEvidence, LimitSpec, LimitValuation};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        ledger::{Ledger, PositionSide},
        lot_cost::{BookEvidence, CostProfile, DepthInput, add, depth, sub, valid_levels},
        market_snapshot::{InstrumentSpec, Stamp},
        trading_terms::TradingTerms,
    },
};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy)]
pub struct ExitValuationMarket<'a> {
    pub spec: &'a InstrumentSpec,
    pub stamp: &'a Stamp,
    pub terms: &'a TradingTerms,
    pub book: BookEvidence<'a>,
    pub profile: CostProfile,
}

fn fresh(effective: u64, available: u64, now: u64, age: u64) -> bool {
    effective > 0 && effective <= available && available <= now && now - effective <= age
}

fn receipt(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512
}

pub(crate) fn valid_spec(config: &LimitSpec, decision: u64, m: ExitValuationMarket<'_>) -> bool {
    let s = m.spec;
    s.symbol == config.ledger.symbol
        && m.terms.symbol() == s.symbol
        && s.contract_type == "LinearPerpetual"
        && s.status == "Trading"
        && s.quote_coin == "USDT"
        && s.settle_coin == "USDT"
        && s.launch_time_ms > 0
        && s.launch_time_ms <= decision
        && (s.delivery_time_ms == 0 || s.delivery_time_ms > decision)
        && s.min_price > Decimal::ZERO
        && s.max_price >= s.min_price
        && s.tick_size > Decimal::ZERO
        && s.qty_step > Decimal::ZERO
        && fresh(
            m.stamp.effective_at_ms,
            m.stamp.available_at_ms,
            decision,
            config.max_valuation_age_ms,
        )
        && receipt(&m.stamp.receipt)
        && m.stamp.raw_sha256.len() == 64
        && m.stamp.raw_sha256.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn valid_market(
    config: &LimitSpec,
    ledger: &Ledger,
    decision: u64,
    m: ExitValuationMarket<'_>,
) -> bool {
    let s = m.spec;
    let book = m.book;
    let age = config.max_valuation_age_ms;
    valid_spec(config, decision, m)
        && book.symbol == s.symbol
        && s.launch_time_ms <= book.effective_at_ms
        && ledger.view().open_quantity.checked_rem(s.qty_step) == Some(Decimal::ZERO)
        && fresh(book.effective_at_ms, book.available_at_ms, decision, age)
        && book.effective_at_ms >= config.start_ms
        && book.effective_at_ms >= ledger.last_available_ms()
        && m.stamp.effective_at_ms <= book.effective_at_ms
        && receipt(book.receipt)
        && valid_levels(book.bids, s, false)
        && valid_levels(book.asks, s, true)
        && book.bids[0].price < book.asks[0].price
}

pub(crate) fn derive(
    config: &LimitSpec,
    ledger: &Ledger,
    decision: u64,
    market: Option<ExitValuationMarket<'_>>,
) -> Result<Option<LimitValuation>, Error> {
    let v = ledger.view();
    let ledger_at = ledger.last_available_ms();
    if decision < config.start_ms || ledger_at > decision {
        return Ok(None);
    }
    let mut derived = LedgerValuationEvidence {
        wallet: v.wallet_balance,
        free_balance: v.free_balance,
        quantity: v.open_quantity,
        entry_notional: v.open_entry_notional,
        mark_equity: v.mark_equity,
        ledger_available_at_ms: ledger_at,
        exit: None,
    };
    let pin = ledger.pin();
    if v.open_quantity.is_zero() {
        return Ok(Some(LimitValuation {
            equity: v.wallet_balance,
            effective_at_ms: decision,
            available_at_ms: decision,
            receipt: format!("ledger:{}", pin.journal_sha256),
            ledger_pin: pin,
            derived: Some(derived),
        }));
    }
    let (Some(m), Some(side), Some(mark)) = (market, v.side, &v.mark) else {
        return Ok(None);
    };
    let s = m.spec;
    let book = m.book;
    let age = config.max_valuation_age_ms;
    if !valid_market(config, ledger, decision, m)
        || !fresh(mark.effective_at_ms, mark.available_at_ms, decision, age)
        || mark.price <= Decimal::ZERO
    {
        return Ok(None);
    }
    let Some(fee) = m.terms.fee_at(book.effective_at_ms, decision) else {
        return Ok(None);
    };
    let extra = match m.profile {
        CostProfile::Baseline => Decimal::new(5, 4),
        CostProfile::Stress => Decimal::new(15, 4),
    };
    let buy = side == PositionSide::Short;
    let levels = if buy { book.asks } else { book.bids };
    let result = depth(DepthInput {
        levels,
        buy,
        quantity: v.open_quantity,
        anchor: levels[0].price,
        shift: Decimal::ZERO,
        extra,
        limit: Decimal::new(5, 3),
        spec: s,
    })?;
    let Some(price) = result.price else {
        return Ok(None);
    };
    let notional = multiply(v.open_quantity, price)?;
    let fee_value = multiply(notional, fee.value.taker_rate)?;
    let pnl = if buy {
        sub(v.open_entry_notional, notional)?
    } else {
        sub(notional, v.open_entry_notional)?
    };
    let equity = sub(add(v.wallet_balance, pnl)?, fee_value)?;
    let book_bytes = serde_json::to_vec(&(
        book.symbol,
        book.effective_at_ms,
        book.available_at_ms,
        book.receipt,
        book.bids,
        book.asks,
    ))
    .map_err(|_| Error::LimitsIntegrity)?;
    derived.exit = Some(ExitValuationEvidence {
        side,
        price,
        depth: result.available,
        fee: fee_value,
        fee_rate: fee.value.taker_rate,
        fee_revision: fee.revision,
        fee_source: fee.source_ref.clone(),
        adverse_fraction: extra,
        spec_receipt: m.stamp.receipt.clone(),
        spec_sha256: m.stamp.raw_sha256.clone(),
        book_sha256: hex::encode(Sha256::digest(book_bytes)),
        mark_effective_at_ms: mark.effective_at_ms,
        mark_available_at_ms: mark.available_at_ms,
    });
    Ok(Some(LimitValuation {
        equity,
        effective_at_ms: book.effective_at_ms,
        available_at_ms: book
            .available_at_ms
            .max(m.stamp.available_at_ms)
            .max(fee.available_at_ms)
            .max(mark.available_at_ms),
        receipt: book.receipt.into(),
        ledger_pin: pin,
        derived: Some(derived),
    }))
}

pub(crate) fn consistent(value: &LimitValuation) -> Result<bool, Error> {
    let Some(e) = &value.derived else {
        return Ok(false);
    };
    if e.ledger_available_at_ms > value.effective_at_ms || e.quantity < Decimal::ZERO {
        return Ok(false);
    }
    let expected = match &e.exit {
        None if e.quantity.is_zero() && e.entry_notional.is_zero() => e.wallet,
        Some(exit)
            if e.quantity > Decimal::ZERO
                && e.entry_notional > Decimal::ZERO
                && exit.price > Decimal::ZERO
                && exit.depth >= e.quantity
                && exit.fee_rate >= Decimal::ZERO
                && exit.fee_rate < Decimal::ONE =>
        {
            let notional = multiply(e.quantity, exit.price)?;
            let fee = multiply(notional, exit.fee_rate)?;
            if exit.fee != fee {
                return Ok(false);
            }
            let pnl = if exit.side == PositionSide::Short {
                sub(e.entry_notional, notional)?
            } else {
                sub(notional, e.entry_notional)?
            };
            sub(add(e.wallet, pnl)?, fee)?
        }
        _ => return Ok(false),
    };
    Ok(expected == value.equity)
}
