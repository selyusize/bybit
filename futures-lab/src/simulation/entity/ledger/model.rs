use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerSpec {
    pub run_id: String,
    pub account_id: String,
    pub symbol: String,
    pub initial_balance: Decimal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionSide {
    Long,
    Short,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LedgerEvent {
    OpenFill {
        position_epoch: u64,
        intent_id: String,
        fill_id: String,
        side: PositionSide,
        quantity: Decimal,
        price: Decimal,
        fee_rate: Decimal,
        collateral: Decimal,
        close_reserve: Decimal,
        effective_at_ms: u64,
        available_at_ms: u64,
    },
    FinishOpening {
        position_epoch: u64,
        intent_id: String,
        available_at_ms: u64,
    },
    CloseFill {
        position_epoch: u64,
        intent_id: String,
        fill_id: String,
        quantity: Decimal,
        price: Decimal,
        fee_rate: Decimal,
        effective_at_ms: u64,
        available_at_ms: u64,
    },
    Mark {
        position_epoch: u64,
        mark_id: String,
        price: Decimal,
        effective_at_ms: u64,
        available_at_ms: u64,
    },
    CorrectFee {
        position_epoch: u64,
        intent_id: String,
        fill_id: String,
        correction_id: String,
        expected_revision: u64,
        corrected_fee_rate: Decimal,
        available_at_ms: u64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerMark {
    pub price: Decimal,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerView {
    pub wallet_balance: Decimal,
    pub realized_pnl: Decimal,
    pub fees_paid: Decimal,
    pub collateral: Decimal,
    pub close_reserve: Decimal,
    pub free_balance: Decimal,
    pub open_quantity: Decimal,
    pub open_entry_notional: Decimal,
    pub unrealized_pnl: Option<Decimal>,
    pub mark_equity: Option<Decimal>,
    pub position_epoch: Option<u64>,
    pub side: Option<PositionSide>,
    pub opening: bool,
    pub mark: Option<LedgerMark>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerRow {
    pub version: u8,
    pub ordinal: u64,
    pub event: LedgerEvent,
    pub cash_delta: Decimal,
    pub realized_delta: Decimal,
    pub fee_delta: Decimal,
    pub corrected_ordinal: Option<u64>,
    pub view: LedgerView,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    pub row: LedgerRow,
    pub chain_sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerPin {
    pub rows: u64,
    pub journal_sha256: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LedgerOutcome {
    Applied { ordinal: u64 },
    Duplicate { ordinal: u64 },
}
