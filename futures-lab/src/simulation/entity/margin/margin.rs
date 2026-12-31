use crate::{
    Error,
    simulation::entity::{
        ledger::{LedgerView, PositionSide},
        market_snapshot::RiskTier,
        trading_terms::{EvidenceKind, TradingTerms},
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

const MODEL_VERSION: &str = "bybit_uta_isolated_linear_2025_09_02_v1";
const EFFECTIVE_FROM_MS: u64 = 1_756_771_200_000;
const PRECISION: u32 = 18;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarginMode {
    IsolatedUta20250902,
    Cross,
    Portfolio,
    Unknown,
}

pub struct MarginRequest<'a> {
    pub mode: MarginMode,
    pub symbol: &'a str,
    pub view: &'a LedgerView,
    pub terms: &'a TradingTerms,
    pub leverage: Decimal,
    pub tick_size: Decimal,
    pub last_price: Option<Decimal>,
    pub as_of_ms: u64,
    pub max_mark_age_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiquidationBoundary {
    Positive { price: Decimal, tier_id: u64 },
    NoPositiveLong,
    AllPositiveMarks,
    OutsideKnownTiers,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarginStatus {
    WithinModel,
    InsufficientMargin,
    TierLeverageExceeded,
    UnknownBoundary,
    Liquidation,
}

#[derive(Debug, Serialize)]
pub struct MarginReport {
    pub model_version: &'static str,
    pub symbol: String,
    pub mode: MarginMode,
    pub position_epoch: u64,
    pub opening: bool,
    pub side: PositionSide,
    pub quantity: Decimal,
    pub entry_notional: Decimal,
    pub leverage: Decimal,
    pub tick_size: Decimal,
    pub mark_price: Decimal,
    pub mark_effective_at_ms: u64,
    pub mark_available_at_ms: u64,
    pub last_price: Option<Decimal>,
    pub as_of_ms: u64,
    pub mark_notional: Decimal,
    pub entry_tier_id: u64,
    pub mark_tier_id: u64,
    pub fee_revision: u64,
    pub fee_evidence: EvidenceKind,
    pub fee_source_ref: String,
    pub tier_revision: u64,
    pub tier_evidence: EvidenceKind,
    pub tier_source_ref: String,
    pub taker_fee_rate: Decimal,
    pub initial_margin: Decimal,
    pub mark_initial_margin_reference: Decimal,
    pub maintenance_margin: Decimal,
    pub estimated_close_reserve: Decimal,
    pub initial_margin_with_close_reserve: Decimal,
    pub maintenance_margin_with_close_reserve: Decimal,
    pub estimated_open_fee: Decimal,
    pub order_cost: Decimal,
    pub actual_collateral: Decimal,
    pub actual_close_reserve: Decimal,
    pub reserve_shortfall: Decimal,
    pub initial_margin_shortfall: Decimal,
    pub free_balance: Decimal,
    pub adjusted_extra_margin: Decimal,
    pub mark_unrealized_pnl: Decimal,
    pub boundary: LiquidationBoundary,
    pub liquidation_triggered: bool,
    pub status: MarginStatus,
}

fn add(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let a = a.normalize();
    let b = b.normalize();
    let scale = a.scale().max(b.scale());
    let left = a
        .mantissa()
        .checked_mul(
            10i128
                .checked_pow(scale - a.scale())
                .ok_or(Error::Arithmetic)?,
        )
        .ok_or(Error::Arithmetic)?;
    let right = b
        .mantissa()
        .checked_mul(
            10i128
                .checked_pow(scale - b.scale())
                .ok_or(Error::Arithmetic)?,
        )
        .ok_or(Error::Arithmetic)?;
    exact(left.checked_add(right).ok_or(Error::Arithmetic)?, scale)
}

fn exact(mut mantissa: i128, mut scale: u32) -> Result<Decimal, Error> {
    while scale > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        scale -= 1;
    }
    Decimal::try_from_i128_with_scale(mantissa, scale).map_err(|_| Error::Arithmetic)
}

fn mul(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let a = a.normalize();
    let b = b.normalize();
    exact(
        a.mantissa()
            .checked_mul(b.mantissa())
            .ok_or(Error::Arithmetic)?,
        a.scale() + b.scale(),
    )
}

fn sub(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    add(a, -b)
}

fn div(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    a.checked_div(b).ok_or(Error::Arithmetic)
}

fn rate(tier: &RiskTier) -> Result<Decimal, Error> {
    div(tier.maintenance_margin_percent, Decimal::from(100))
}

fn margin_tiers(tiers: &[RiskTier]) -> Result<(), Error> {
    let mut previous_limit = Decimal::ZERO;
    let mut previous_rate = Decimal::ZERO;
    let mut previous_deduction = Decimal::ZERO;
    for tier in tiers {
        let r = rate(tier)?;
        if r <= Decimal::ZERO || r >= Decimal::ONE || tier.limit_notional <= previous_limit {
            return Err(Error::MarginTierCoverage);
        }
        let expected = add(
            previous_deduction,
            mul(previous_limit, sub(r, previous_rate)?)?,
        )?;
        if expected != tier.maintenance_margin_deduction {
            return Err(Error::MarginTierCoverage);
        }
        previous_limit = tier.limit_notional;
        previous_rate = r;
        previous_deduction = expected;
    }
    Ok(())
}

fn tier_at(tiers: &[RiskTier], value: Decimal) -> Result<&RiskTier, Error> {
    tiers
        .iter()
        .find(|tier| value <= tier.limit_notional)
        .ok_or(Error::MarginTierCoverage)
}

fn root_terms(
    side: PositionSide,
    tier: &RiskTier,
    entry: Decimal,
    initial: Decimal,
    adjusted_extra: Decimal,
) -> Result<(Decimal, Decimal), Error> {
    let mm = rate(tier)?;
    match side {
        PositionSide::Long => Ok((
            sub(
                sub(sub(entry, initial)?, adjusted_extra)?,
                tier.maintenance_margin_deduction,
            )?,
            sub(Decimal::ONE, mm)?,
        )),
        PositionSide::Short => Ok((
            add(
                add(add(entry, initial)?, adjusted_extra)?,
                tier.maintenance_margin_deduction,
            )?,
            add(Decimal::ONE, mm)?,
        )),
    }
}

fn conservative_tick(
    numerator: Decimal,
    denominator: Decimal,
    step: Decimal,
    side: PositionSide,
) -> Result<Decimal, Error> {
    let price = div(numerator, denominator)?;
    let remainder = price.checked_rem(step).ok_or(Error::Arithmetic)?;
    let floor = sub(price, remainder)?;
    let candidate = mul(floor, denominator)?;
    match side {
        PositionSide::Long if candidate < numerator => add(floor, step),
        PositionSide::Short if candidate > numerator => sub(floor, step),
        _ => Ok(floor),
    }
}

fn boundary(
    side: PositionSide,
    tiers: &[RiskTier],
    quantity: Decimal,
    entry: Decimal,
    initial: Decimal,
    adjusted_extra: Decimal,
    step: Decimal,
) -> Result<LiquidationBoundary, Error> {
    let mut low = Decimal::ZERO;
    for tier in tiers {
        let (num, factor) = root_terms(side, tier, entry, initial, adjusted_extra)?;
        if low.is_zero() && num <= Decimal::ZERO {
            return Ok(match side {
                PositionSide::Long => LiquidationBoundary::NoPositiveLong,
                PositionSide::Short => LiquidationBoundary::AllPositiveMarks,
            });
        }
        if num > mul(low, factor)? && num <= mul(tier.limit_notional, factor)? {
            let price = conservative_tick(num, mul(quantity, factor)?, step, side)?;
            if price.is_zero() {
                return Ok(LiquidationBoundary::AllPositiveMarks);
            }
            return Ok(LiquidationBoundary::Positive {
                price,
                tier_id: tier.id,
            });
        }
        low = tier.limit_notional;
    }
    Ok(LiquidationBoundary::OutsideKnownTiers)
}

pub(crate) fn evaluate(input: MarginRequest<'_>) -> Result<MarginReport, Error> {
    if input.mode != MarginMode::IsolatedUta20250902 || input.as_of_ms < EFFECTIVE_FROM_MS {
        return Err(Error::UnsupportedMarginMode);
    }
    let view = input.view;
    let side = view.side.ok_or(Error::InvalidMargin)?;
    let epoch = view
        .position_epoch
        .filter(|epoch| *epoch > 0)
        .ok_or(Error::InvalidMargin)?;
    let mark = view.mark.as_ref().ok_or(Error::InvalidMargin)?;
    if input.symbol != input.terms.symbol()
        || !matches!(input.symbol, "BTCUSDT" | "ETHUSDT")
        || view.open_quantity <= Decimal::ZERO
        || view.open_entry_notional <= Decimal::ZERO
        || view.collateral < Decimal::ZERO
        || view.close_reserve < Decimal::ZERO
        || input.leverage < Decimal::ONE
        || input.tick_size <= Decimal::ZERO
        || mark.price <= Decimal::ZERO
        || mark.effective_at_ms == 0
        || mark.available_at_ms < mark.effective_at_ms
        || mark.available_at_ms > input.as_of_ms
        || input.max_mark_age_ms == 0
        || input.as_of_ms - mark.effective_at_ms > input.max_mark_age_ms
        || input.last_price.is_some_and(|p| p <= Decimal::ZERO)
        || sub(
            sub(view.wallet_balance, view.collateral)?,
            view.close_reserve,
        )? != view.free_balance
    {
        return Err(Error::InvalidMargin);
    }
    let fee = input
        .terms
        .fee_at(input.as_of_ms, input.as_of_ms)
        .ok_or(Error::MarginTerms)?;
    let schedule = input
        .terms
        .tier_at(input.as_of_ms, input.as_of_ms)
        .ok_or(Error::MarginTerms)?;
    let tiers = &schedule.value.tiers;
    margin_tiers(tiers)?;

    let entry = view.open_entry_notional;
    let quantity = view.open_quantity;
    let mark_notional = mul(quantity, mark.price)?;
    let entry_tier = tier_at(tiers, entry)?;
    let current_tier = tier_at(tiers, mark_notional)?;
    let f = fee.value.taker_rate;
    let im = div(entry, input.leverage)?
        .round_dp_with_strategy(PRECISION, RoundingStrategy::ToPositiveInfinity);
    let mark_im = div(mark_notional, input.leverage)?
        .round_dp_with_strategy(PRECISION, RoundingStrategy::ToPositiveInfinity);
    let reference_close_notional = match side {
        PositionSide::Long => sub(
            entry,
            div(entry, input.leverage)?
                .round_dp_with_strategy(PRECISION, RoundingStrategy::ToNegativeInfinity),
        )?
        .max(Decimal::ZERO),
        PositionSide::Short => add(entry, im)?,
    };
    let close = mul(reference_close_notional, f)?
        .round_dp_with_strategy(PRECISION, RoundingStrategy::ToPositiveInfinity);
    let open =
        mul(entry, f)?.round_dp_with_strategy(PRECISION, RoundingStrategy::ToPositiveInfinity);
    let mm = sub(
        mul(mark_notional, rate(current_tier)?)?,
        current_tier.maintenance_margin_deduction,
    )?
    .round_dp_with_strategy(PRECISION, RoundingStrategy::ToPositiveInfinity);
    let reserve_shortfall = sub(close, view.close_reserve)?.max(Decimal::ZERO);
    let initial_shortfall = sub(im, view.collateral)?.max(Decimal::ZERO);
    let extra = sub(sub(view.collateral, im)?, reserve_shortfall)?;
    let extra_divisor = match side {
        PositionSide::Long => sub(Decimal::ONE, f)?,
        PositionSide::Short => add(Decimal::ONE, f)?,
    };
    let adjusted_extra = div(extra, extra_divisor)?
        .round_dp_with_strategy(PRECISION, RoundingStrategy::ToNegativeInfinity);
    let boundary = boundary(
        side,
        tiers,
        quantity,
        entry,
        im,
        adjusted_extra,
        input.tick_size,
    )?;
    let (num, factor) = root_terms(side, current_tier, entry, im, adjusted_extra)?;
    let comparable = mul(mark_notional, factor)?;
    let exact_breach = match side {
        PositionSide::Long => comparable <= num,
        PositionSide::Short => comparable >= num,
    };
    // Mark, not LTP; the tick-rounded boundary can trigger conservatively earlier.
    let rounded_breach = match (side, boundary) {
        (PositionSide::Long, LiquidationBoundary::Positive { price, .. }) => mark.price <= price,
        (PositionSide::Short, LiquidationBoundary::Positive { price, .. }) => mark.price >= price,
        (_, LiquidationBoundary::AllPositiveMarks) => true,
        _ => false,
    };
    let liquidation_triggered = exact_breach || rounded_breach;
    let status = if liquidation_triggered {
        MarginStatus::Liquidation
    } else if boundary == LiquidationBoundary::OutsideKnownTiers {
        MarginStatus::UnknownBoundary
    } else if input.leverage > entry_tier.max_leverage || input.leverage > current_tier.max_leverage
    {
        MarginStatus::TierLeverageExceeded
    } else if initial_shortfall > Decimal::ZERO
        || reserve_shortfall > Decimal::ZERO
        || view.free_balance < Decimal::ZERO
    {
        MarginStatus::InsufficientMargin
    } else {
        MarginStatus::WithinModel
    };
    let pnl = match side {
        PositionSide::Long => sub(mark_notional, entry)?,
        PositionSide::Short => sub(entry, mark_notional)?,
    };
    Ok(MarginReport {
        model_version: MODEL_VERSION,
        symbol: input.symbol.to_owned(),
        mode: input.mode,
        position_epoch: epoch,
        opening: view.opening,
        side,
        quantity,
        entry_notional: entry,
        leverage: input.leverage,
        tick_size: input.tick_size,
        mark_price: mark.price,
        mark_effective_at_ms: mark.effective_at_ms,
        mark_available_at_ms: mark.available_at_ms,
        last_price: input.last_price,
        as_of_ms: input.as_of_ms,
        mark_notional,
        entry_tier_id: entry_tier.id,
        mark_tier_id: current_tier.id,
        fee_revision: fee.revision,
        fee_evidence: fee.evidence,
        fee_source_ref: fee.source_ref.clone(),
        tier_revision: schedule.revision,
        tier_evidence: schedule.evidence,
        tier_source_ref: schedule.source_ref.clone(),
        taker_fee_rate: f,
        initial_margin: im,
        mark_initial_margin_reference: mark_im,
        maintenance_margin: mm,
        estimated_close_reserve: close,
        initial_margin_with_close_reserve: add(im, close)?,
        maintenance_margin_with_close_reserve: add(mm, close)?,
        estimated_open_fee: open,
        order_cost: add(add(im, close)?, open)?,
        actual_collateral: view.collateral,
        actual_close_reserve: view.close_reserve,
        reserve_shortfall,
        initial_margin_shortfall: initial_shortfall,
        free_balance: view.free_balance,
        adjusted_extra_margin: adjusted_extra,
        mark_unrealized_pnl: pnl,
        boundary,
        liquidation_triggered,
        status,
    })
}
