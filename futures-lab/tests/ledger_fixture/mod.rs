use futures_lab::{LedgerEvent, LedgerSpec, PositionSide};
use rust_decimal::Decimal;
use std::str::FromStr;

pub fn d(value: &str) -> Decimal {
    Decimal::from_str(value).unwrap()
}

pub fn spec() -> LedgerSpec {
    LedgerSpec {
        run_id: "run-1".into(),
        account_id: "virtual-1".into(),
        symbol: "BTCUSDT".into(),
        initial_balance: d("100"),
    }
}

pub fn open(side: PositionSide) -> LedgerEvent {
    LedgerEvent::OpenFill {
        position_epoch: 1,
        intent_id: "entry-1".into(),
        fill_id: "fill-1".into(),
        side,
        quantity: d("0.01"),
        price: d("2000"),
        fee_rate: d("0.00055"),
        collateral: d("20"),
        close_reserve: d("0.02"),
        effective_at_ms: 100,
        available_at_ms: 101,
    }
}

pub fn finish() -> LedgerEvent {
    LedgerEvent::FinishOpening {
        position_epoch: 1,
        intent_id: "entry-1".into(),
        available_at_ms: 102,
    }
}

pub fn close(id: &str, quantity: &str, at: u64) -> LedgerEvent {
    LedgerEvent::CloseFill {
        position_epoch: 1,
        intent_id: "exit-1".into(),
        fill_id: id.into(),
        quantity: d(quantity),
        price: d("2100"),
        fee_rate: d("0.00055"),
        effective_at_ms: at,
        available_at_ms: at + 1,
    }
}
