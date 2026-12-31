use super::Command;
use crate::{
    Error,
    simulation::{entity::market_snapshot::MarketSnapshot, port::public_market::Source},
};
use rust_decimal::Decimal;
use std::collections::BTreeSet;

pub(crate) struct Handler<S> {
    source: S,
}

impl<S: Source> Handler<S> {
    pub(crate) fn new(source: S) -> Self {
        Self { source }
    }

    pub(crate) async fn handle(&self, command: Command<'_>) -> Result<MarketSnapshot, Error> {
        if !matches!(command.symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        if command.max_age_ms == 0 {
            return Err(Error::ExpiredSnapshot);
        }
        let input = self.source.read(command.symbol).await?;
        for stamp in [&input.spec.stamp, &input.ticker.stamp, &input.tiers.stamp] {
            if stamp.effective_at_ms == 0
                || stamp.effective_at_ms > stamp.available_at_ms
                || stamp.available_at_ms > input.checked_at_ms
                || input.checked_at_ms - stamp.effective_at_ms > command.max_age_ms
            {
                return Err(Error::ExpiredSnapshot);
            }
        }
        if input.spec.stamp.available_at_ms > input.ticker.stamp.available_at_ms
            || input.ticker.stamp.available_at_ms > input.tiers.stamp.available_at_ms
        {
            return Err(Error::ExpiredSnapshot);
        }
        if [
            &input.spec.category,
            &input.ticker.category,
            &input.tiers.category,
        ]
        .into_iter()
        .any(|category| category != "linear")
        {
            return Err(Error::InvalidInstrument);
        }
        let spec = input.spec.value;
        if spec.symbol != command.symbol
            || spec.contract_type != "LinearPerpetual"
            || spec.status != "Trading"
            || spec.settle_coin != "USDT"
            || spec.quote_coin != "USDT"
            || spec.launch_time_ms == 0
            || spec.launch_time_ms > input.spec.stamp.effective_at_ms
            || spec.delivery_time_ms != 0
            || [
                spec.min_price,
                spec.max_price,
                spec.tick_size,
                spec.min_qty,
                spec.qty_step,
                spec.min_notional,
                spec.max_market_qty,
                spec.min_leverage,
                spec.max_leverage,
                spec.leverage_step,
            ]
            .into_iter()
            .any(|value| value <= Decimal::ZERO)
            || spec.max_price < spec.min_price
            || spec.max_market_qty < spec.min_qty
            || spec.min_qty.checked_rem(spec.qty_step) != Some(Decimal::ZERO)
            || spec.min_price.checked_rem(spec.tick_size) != Some(Decimal::ZERO)
            || spec.max_price.checked_rem(spec.tick_size) != Some(Decimal::ZERO)
            || spec.max_market_qty.checked_rem(spec.qty_step) != Some(Decimal::ZERO)
            || spec.min_leverage.checked_rem(spec.leverage_step) != Some(Decimal::ZERO)
            || spec.max_leverage.checked_rem(spec.leverage_step) != Some(Decimal::ZERO)
            || spec.min_leverage < Decimal::ONE
            || spec.max_leverage < spec.min_leverage
            || spec.funding_interval_minutes == 0
            || spec.upper_funding_rate < Decimal::ZERO
            || spec.lower_funding_rate > Decimal::ZERO
            || spec.upper_funding_rate >= Decimal::ONE
            || spec.lower_funding_rate <= -Decimal::ONE
        {
            return Err(Error::InvalidInstrument);
        }
        let ticker = input.ticker.value;
        if ticker.symbol != command.symbol
            || [
                ticker.last_price,
                ticker.mark_price,
                ticker.index_price,
                ticker.bid_price,
                ticker.ask_price,
                ticker.bid_qty,
                ticker.ask_qty,
            ]
            .into_iter()
            .any(|value| value <= Decimal::ZERO)
            || ticker.bid_price > ticker.ask_price
            || ticker.estimated_funding_rate > spec.upper_funding_rate
            || ticker.estimated_funding_rate < spec.lower_funding_rate
            || ticker.next_funding_time_ms <= input.checked_at_ms
            || ticker.next_funding_time_ms - input.ticker.stamp.effective_at_ms
                > u64::from(spec.funding_interval_minutes) * 60_000
        {
            return Err(Error::InvalidTicker);
        }
        let mut tiers = input.tiers.value;
        tiers.sort_by_key(|tier| tier.limit_notional);
        let mut ids = BTreeSet::new();
        let hundred = Decimal::from(100);
        if tiers.is_empty() {
            return Err(Error::InvalidRiskTier);
        }
        for (index, tier) in tiers.iter().enumerate() {
            if tier.symbol != command.symbol
                || tier.id == 0
                || !ids.insert(tier.id)
                || tier.lowest != (index == 0)
                || tier.limit_notional <= Decimal::ZERO
                || tier.maintenance_margin_percent <= Decimal::ZERO
                || tier.initial_margin_percent < tier.maintenance_margin_percent
                || tier.initial_margin_percent > hundred
                || tier.max_leverage < spec.min_leverage
                || tier.max_leverage > spec.max_leverage
                || tier.maintenance_margin_deduction < Decimal::ZERO
                || (index == 0 && tier.maintenance_margin_deduction != Decimal::ZERO)
            {
                return Err(Error::InvalidRiskTier);
            }
            let implied_initial_percent = hundred
                .checked_div(tier.max_leverage)
                .ok_or(Error::InvalidRiskTier)?;
            if (tier.initial_margin_percent - implied_initial_percent).abs() > Decimal::new(1, 2) {
                return Err(Error::InvalidRiskTier);
            }
            if index > 0 {
                let previous = &tiers[index - 1];
                if tier.limit_notional <= previous.limit_notional
                    || tier.maintenance_margin_percent < previous.maintenance_margin_percent
                    || tier.initial_margin_percent < previous.initial_margin_percent
                    || tier.max_leverage > previous.max_leverage
                    || tier.maintenance_margin_deduction < previous.maintenance_margin_deduction
                {
                    return Err(Error::InvalidRiskTier);
                }
                let expected_deduction = previous
                    .limit_notional
                    .checked_mul(
                        tier.maintenance_margin_percent - previous.maintenance_margin_percent,
                    )
                    .and_then(|amount| amount.checked_div(hundred))
                    .and_then(|amount| amount.checked_add(previous.maintenance_margin_deduction))
                    .ok_or(Error::InvalidRiskTier)?;
                let difference = tier
                    .maintenance_margin_deduction
                    .checked_sub(expected_deduction)
                    .ok_or(Error::InvalidRiskTier)?
                    .abs();
                if difference > Decimal::new(1, 2) {
                    return Err(Error::InvalidRiskTier);
                }
            }
        }
        Ok(MarketSnapshot {
            spec,
            ticker,
            tiers,
            spec_stamp: input.spec.stamp,
            ticker_stamp: input.ticker.stamp,
            tiers_stamp: input.tiers.stamp,
            checked_at_ms: input.checked_at_ms,
        })
    }
}
