use super::BookLevel;
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::{multiply, units},
        market_snapshot::InstrumentSpec,
    },
};
use rust_decimal::Decimal;

pub(super) fn add(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let v = a.checked_add(b).ok_or(Error::Arithmetic)?;
    if v.checked_sub(a) != Some(b) || v.checked_sub(b) != Some(a) {
        return Err(Error::Arithmetic);
    }
    Ok(v)
}

pub(super) fn sub(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    add(a, -b)
}

pub(super) fn valid_levels(levels: &[BookLevel], spec: &InstrumentSpec, buy: bool) -> bool {
    !levels.is_empty()
        && levels.len() <= 50
        && levels.iter().all(|l| {
            l.price >= spec.min_price
                && l.price <= spec.max_price
                && l.quantity > Decimal::ZERO
                && l.price.checked_rem(spec.tick_size) == Some(Decimal::ZERO)
                && l.quantity.checked_rem(spec.qty_step) == Some(Decimal::ZERO)
        })
        && levels.windows(2).all(|p| {
            if buy {
                p[0].price < p[1].price
            } else {
                p[0].price > p[1].price
            }
        })
}

pub(super) struct Depth {
    pub available: Decimal,
    pub price: Option<Decimal>,
    pub minimum_price: Option<Decimal>,
}

pub(super) struct DepthInput<'a> {
    pub levels: &'a [BookLevel],
    pub buy: bool,
    pub quantity: Decimal,
    pub anchor: Decimal,
    pub shift: Decimal,
    pub extra: Decimal,
    pub limit: Decimal,
    pub spec: &'a InstrumentSpec,
}

pub(super) fn depth(input: DepthInput<'_>) -> Result<Depth, Error> {
    let adverse = if input.buy {
        add(Decimal::ONE, input.extra)?
    } else {
        sub(Decimal::ONE, input.extra)?
    };
    let limit_factor = if input.buy {
        add(Decimal::ONE, input.limit)?
    } else {
        sub(Decimal::ONE, input.limit)?
    };
    let limit = multiply(input.anchor, limit_factor)?;
    let mut available = Decimal::ZERO;
    let mut left = input.quantity;
    let mut value = Decimal::ZERO;
    let mut minimum_price = None;
    for level in input.levels {
        let shifted = add(level.price, input.shift)?;
        if shifted <= Decimal::ZERO {
            break;
        }
        let stressed = multiply(shifted, adverse)?;
        let rounded = multiply(
            units(stressed, input.spec.tick_size, input.buy)?,
            input.spec.tick_size,
        )?;
        if rounded < input.spec.min_price
            || rounded > input.spec.max_price
            || (input.buy && rounded > limit)
            || (!input.buy && rounded < limit)
        {
            break;
        }
        available = add(available, level.quantity)?;
        let take = left.min(level.quantity);
        if take > Decimal::ZERO {
            value = add(value, multiply(take, rounded)?)?;
            left = sub(left, take)?;
            let lower = shifted.min(rounded);
            minimum_price = Some(minimum_price.map_or(lower, |prev: Decimal| prev.min(lower)));
        }
    }
    let price = if left.is_zero() {
        Some(multiply(
            units(
                value,
                multiply(input.quantity, input.spec.tick_size)?,
                input.buy,
            )?,
            input.spec.tick_size,
        )?)
    } else {
        None
    };
    Ok(Depth {
        available,
        price,
        minimum_price,
    })
}
