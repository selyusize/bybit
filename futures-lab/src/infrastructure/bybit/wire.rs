use crate::simulation::entity::market_snapshot::{InstrumentSpec, RiskTier, Ticker};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de::Error};
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Envelope {
    pub ret_code: i64,
    pub time: Option<u64>,
    pub result: Option<Box<serde_json::value::RawValue>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct List<T> {
    pub category: String,
    pub list: Vec<T>,
    #[serde(default)]
    pub next_page_cursor: String,
}

struct Exact(Decimal);

impl<'de> Deserialize<'de> for Exact {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let value = match value {
            Value::String(value) => value,
            Value::Number(value) => value.to_string(),
            _ => return Err(D::Error::custom("expected decimal")),
        };
        Decimal::from_str_exact(&value)
            .map(Self)
            .map_err(D::Error::custom)
    }
}

fn timestamp<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    String::deserialize(deserializer)?
        .parse()
        .map_err(D::Error::custom)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PriceFilter {
    min_price: Exact,
    max_price: Exact,
    tick_size: Exact,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LotSizeFilter {
    min_order_qty: Exact,
    qty_step: Exact,
    min_notional_value: Exact,
    max_mkt_order_qty: Option<Exact>,
    max_market_order_qty: Option<Exact>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeverageFilter {
    min_leverage: Exact,
    max_leverage: Exact,
    leverage_step: Exact,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpecWire {
    symbol: String,
    contract_type: String,
    status: String,
    quote_coin: String,
    settle_coin: String,
    #[serde(deserialize_with = "timestamp")]
    launch_time: u64,
    #[serde(deserialize_with = "timestamp")]
    delivery_time: u64,
    price_filter: PriceFilter,
    lot_size_filter: LotSizeFilter,
    leverage_filter: LeverageFilter,
    funding_interval: u32,
    upper_funding_rate: Exact,
    lower_funding_rate: Exact,
}

impl TryFrom<SpecWire> for InstrumentSpec {
    type Error = crate::Error;
    fn try_from(wire: SpecWire) -> Result<Self, Self::Error> {
        let max_market_qty = match (
            wire.lot_size_filter.max_mkt_order_qty,
            wire.lot_size_filter.max_market_order_qty,
        ) {
            (Some(old), Some(new)) if old.0 == new.0 => new.0,
            (Some(value), None) | (None, Some(value)) => value.0,
            _ => return Err(crate::Error::InvalidInstrument),
        };
        Ok(Self {
            symbol: wire.symbol,
            contract_type: wire.contract_type,
            status: wire.status,
            quote_coin: wire.quote_coin,
            settle_coin: wire.settle_coin,
            launch_time_ms: wire.launch_time,
            delivery_time_ms: wire.delivery_time,
            min_price: wire.price_filter.min_price.0,
            max_price: wire.price_filter.max_price.0,
            tick_size: wire.price_filter.tick_size.0,
            min_qty: wire.lot_size_filter.min_order_qty.0,
            qty_step: wire.lot_size_filter.qty_step.0,
            min_notional: wire.lot_size_filter.min_notional_value.0,
            max_market_qty,
            min_leverage: wire.leverage_filter.min_leverage.0,
            max_leverage: wire.leverage_filter.max_leverage.0,
            leverage_step: wire.leverage_filter.leverage_step.0,
            funding_interval_minutes: wire.funding_interval,
            upper_funding_rate: wire.upper_funding_rate.0,
            lower_funding_rate: wire.lower_funding_rate.0,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TickerWire {
    symbol: String,
    last_price: Exact,
    mark_price: Exact,
    index_price: Exact,
    bid1_price: Exact,
    ask1_price: Exact,
    bid1_size: Exact,
    ask1_size: Exact,
    funding_rate: Exact,
    #[serde(deserialize_with = "timestamp")]
    next_funding_time: u64,
}

impl From<TickerWire> for Ticker {
    fn from(wire: TickerWire) -> Self {
        Self {
            symbol: wire.symbol,
            last_price: wire.last_price.0,
            mark_price: wire.mark_price.0,
            index_price: wire.index_price.0,
            bid_price: wire.bid1_price.0,
            ask_price: wire.ask1_price.0,
            bid_qty: wire.bid1_size.0,
            ask_qty: wire.ask1_size.0,
            estimated_funding_rate: wire.funding_rate.0,
            next_funding_time_ms: wire.next_funding_time,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RiskWire {
    id: u64,
    symbol: String,
    risk_limit_value: Exact,
    maintenance_margin: Exact,
    initial_margin: Exact,
    is_lowest_risk: u8,
    max_leverage: Exact,
    mm_deduction: Exact,
}

impl TryFrom<RiskWire> for RiskTier {
    type Error = crate::Error;

    fn try_from(wire: RiskWire) -> Result<Self, Self::Error> {
        let lowest = match wire.is_lowest_risk {
            0 => false,
            1 => true,
            _ => return Err(crate::Error::InvalidRiskTier),
        };
        Ok(Self {
            id: wire.id,
            symbol: wire.symbol,
            limit_notional: wire.risk_limit_value.0,
            maintenance_margin_percent: wire.maintenance_margin.0,
            initial_margin_percent: wire.initial_margin.0,
            lowest,
            max_leverage: wire.max_leverage.0,
            maintenance_margin_deduction: wire.mm_deduction.0,
        })
    }
}
