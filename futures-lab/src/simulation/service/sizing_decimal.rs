use crate::Error;
use rust_decimal::Decimal;

pub(crate) fn multiply(left: Decimal, right: Decimal) -> Result<Decimal, Error> {
    let left = left.normalize();
    let right = right.normalize();
    let mut mantissa = left
        .mantissa()
        .checked_mul(right.mantissa())
        .ok_or(Error::Arithmetic)?;
    let mut scale = left.scale() + right.scale();
    while scale > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        scale -= 1;
    }
    Decimal::try_from_i128_with_scale(mantissa, scale).map_err(|_| Error::Arithmetic)
}

pub(crate) fn units(amount: Decimal, unit: Decimal, round_up: bool) -> Result<Decimal, Error> {
    if amount < Decimal::ZERO || unit <= Decimal::ZERO {
        return Err(Error::Arithmetic);
    }
    let remainder = amount.checked_rem(unit).ok_or(Error::Arithmetic)?;
    let divisible = amount.checked_sub(remainder).ok_or(Error::Arithmetic)?;
    let count = divisible.checked_div(unit).ok_or(Error::Arithmetic)?;
    if count.fract() != Decimal::ZERO || multiply(count, unit)? != divisible {
        return Err(Error::Arithmetic);
    }
    if round_up && remainder != Decimal::ZERO {
        count.checked_add(Decimal::ONE).ok_or(Error::Arithmetic)
    } else {
        Ok(count)
    }
}
