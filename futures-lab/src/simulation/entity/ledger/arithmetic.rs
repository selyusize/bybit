use crate::Error;
use rust_decimal::Decimal;

pub(super) fn decimal(mut mantissa: i128, mut scale: u32) -> Result<Decimal, Error> {
    while scale > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        scale -= 1;
    }
    Decimal::try_from_i128_with_scale(mantissa, scale).map_err(|_| Error::Arithmetic)
}

pub(super) fn add(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let a = a.normalize();
    let b = b.normalize();
    let scale = a.scale().max(b.scale());
    let left = a
        .mantissa()
        .checked_mul(power(scale - a.scale())?)
        .ok_or(Error::Arithmetic)?;
    let right = b
        .mantissa()
        .checked_mul(power(scale - b.scale())?)
        .ok_or(Error::Arithmetic)?;
    decimal(left.checked_add(right).ok_or(Error::Arithmetic)?, scale)
}

pub(super) fn sub(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    add(a, -b)
}

pub(super) fn mul(a: Decimal, b: Decimal) -> Result<Decimal, Error> {
    let a = a.normalize();
    let b = b.normalize();
    decimal(
        a.mantissa()
            .checked_mul(b.mantissa())
            .ok_or(Error::Arithmetic)?,
        a.scale() + b.scale(),
    )
}

fn power(scale: u32) -> Result<i128, Error> {
    10i128.checked_pow(scale).ok_or(Error::Arithmetic)
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

pub(super) fn allocate(
    amount: Decimal,
    cumulative: Decimal,
    total: Decimal,
) -> Result<Decimal, Error> {
    if amount < Decimal::ZERO
        || cumulative < Decimal::ZERO
        || total <= Decimal::ZERO
        || cumulative > total
    {
        return Err(Error::Arithmetic);
    }
    if cumulative == total {
        return Ok(amount);
    }
    if amount == Decimal::ZERO || cumulative == Decimal::ZERO {
        return Ok(Decimal::ZERO);
    }
    let amount = amount.normalize();
    let cumulative = cumulative.normalize();
    let total = total.normalize();
    let scale = 18i32 + total.scale() as i32 - amount.scale() as i32 - cumulative.scale() as i32;
    let mut numerator = [
        amount.mantissa(),
        cumulative.mantissa(),
        power(scale.max(0) as u32)?,
    ];
    let mut denominator = [total.mantissa(), power((-scale).max(0) as u32)?];
    for a in &mut numerator {
        for b in &mut denominator {
            let divisor = gcd(*a, *b);
            *a /= divisor;
            *b /= divisor;
        }
    }
    let n = numerator
        .into_iter()
        .try_fold(1i128, |a, b| a.checked_mul(b).ok_or(Error::Arithmetic))?;
    let d = denominator
        .into_iter()
        .try_fold(1i128, |a, b| a.checked_mul(b).ok_or(Error::Arithmetic))?;
    decimal(n / d, 18)
}
