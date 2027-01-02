use super::period::{EquityRange, TARGET, WeekLane, WeekStatus};
use rust_decimal::Decimal;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WeekCountRange {
    pub minimum: u64,
    pub maximum: u64,
}

#[derive(Debug, Serialize)]
pub struct WeeklyStatistics {
    pub full_weeks: u64,
    pub known_weeks: u64,
    pub unknown_weeks: u64,
    pub minimum_return: Option<EquityRange>,
    pub median_return: Option<EquityRange>,
    pub arithmetic_mean: Option<EquityRange>,
    pub geometric_mean: Option<EquityRange>,
    pub cumulative_return: Option<EquityRange>,
    pub success_fraction: Option<EquityRange>,
    pub longest_below_target: WeekCountRange,
    pub return_statistics_unknown: Option<&'static str>,
    pub method: &'static str,
}

fn mean(values: &[Decimal]) -> Option<Decimal> {
    values
        .iter()
        .try_fold(Decimal::ZERO, |sum, &v| sum.checked_add(v))?
        .checked_div(Decimal::from(values.len() as u64))
}

fn median(values: &[Decimal]) -> Option<Decimal> {
    let n = values.len();
    let m = values[n / 2];
    if n.is_multiple_of(2) {
        let left = values[n / 2 - 1];
        match left.checked_add(m) {
            Some(sum) => sum.checked_div(Decimal::TWO),
            None => left.checked_add(m.checked_sub(left)?.checked_div(Decimal::TWO)?),
        }
    } else {
        Some(m)
    }
}

fn growth(values: &[Decimal]) -> Option<Decimal> {
    if values.contains(&-Decimal::ONE) {
        return Some(Decimal::ZERO);
    }
    values.iter().try_fold(Decimal::ONE, |product, &v| {
        let factor = Decimal::ONE.checked_add(v)?;
        let result = product.checked_mul(factor)?;
        (factor > Decimal::ZERO && result > Decimal::ZERO).then_some(result)
    })
}

fn power(mut base: Decimal, mut n: u64) -> Option<Decimal> {
    let mut result = Decimal::ONE;
    while n > 0 {
        if n & 1 == 1 {
            result = result.checked_mul(base)?;
        }
        n >>= 1;
        if n > 0 {
            base = base.checked_mul(base)?;
        }
    }
    Some(result)
}

fn geometric(product: Decimal, n: u64) -> Option<Decimal> {
    if n == 1 || product == Decimal::ZERO || product == Decimal::ONE {
        return product.checked_sub(Decimal::ONE);
    }
    let mut lower = if product < Decimal::ONE {
        product
    } else {
        Decimal::ONE
    };
    let mut upper = product.max(Decimal::ONE);
    // Decimal arithmetic has finite precision; the midpoint is an estimate,
    // not an exact root or statistical confidence bound.
    for _ in 0..192 {
        let midpoint = lower.checked_add(upper.checked_sub(lower)?.checked_div(Decimal::TWO)?)?;
        if midpoint == lower || midpoint == upper {
            break;
        }
        match power(midpoint, n) {
            Some(p) if p == product => return midpoint.checked_sub(Decimal::ONE),
            Some(p) if p < product => lower = midpoint,
            _ => upper = midpoint,
        }
    }
    lower
        .checked_add(upper.checked_sub(lower)?.checked_div(Decimal::TWO)?)?
        .checked_sub(Decimal::ONE)
}

fn interval(minimum: Option<Decimal>, maximum: Option<Decimal>) -> Option<EquityRange> {
    let minimum = minimum?.normalize();
    let maximum = maximum?.normalize();
    (minimum <= maximum).then_some(EquityRange { minimum, maximum })
}

impl WeeklyStatistics {
    pub(super) fn from_weeks<'a>(weeks: impl Iterator<Item = &'a WeekLane>) -> Self {
        let mut result = Self {
            full_weeks: 0,
            known_weeks: 0,
            unknown_weeks: 0,
            minimum_return: None,
            median_return: None,
            arithmetic_mean: None,
            geometric_mean: None,
            cumulative_return: None,
            success_fraction: None,
            longest_below_target: WeekCountRange {
                minimum: 0,
                maximum: 0,
            },
            return_statistics_unknown: Some("no_full_weeks"),
            method: "full_weeks_only_interval_endpoints_decimal_approximation_not_confidence_bounds",
        };
        let mut minimum = Vec::new();
        let mut maximum = Vec::new();
        let mut certain_success = 0u64;
        let mut possible_success = 0u64;
        let mut certain_streak = 0u64;
        let mut possible_streak = 0u64;
        let mut invalid = false;
        for week in weeks.filter(|w| w.status != WeekStatus::Partial) {
            result.full_weeks += 1;
            let known = week.return_fraction.filter(|r| r.minimum <= r.maximum);
            invalid |= week.return_fraction.is_some() && known.is_none();
            if let Some(range) = known {
                minimum.push(range.minimum);
                maximum.push(range.maximum);
                result.known_weeks += 1;
            } else {
                result.unknown_weeks += 1;
            }
            certain_success += u64::from(known.is_some_and(|r| r.minimum >= TARGET));
            possible_success += u64::from(known.is_none_or(|r| r.maximum >= TARGET));
            certain_streak = if known.is_some_and(|r| r.maximum < TARGET) {
                certain_streak + 1
            } else {
                0
            };
            possible_streak = if known.is_none_or(|r| r.minimum < TARGET) {
                possible_streak + 1
            } else {
                0
            };
            result.longest_below_target.minimum =
                result.longest_below_target.minimum.max(certain_streak);
            result.longest_below_target.maximum =
                result.longest_below_target.maximum.max(possible_streak);
        }
        if result.full_weeks == 0 {
            return result;
        }
        let denominator = Decimal::from(result.full_weeks);
        result.success_fraction = interval(
            Decimal::from(certain_success).checked_div(denominator),
            Decimal::from(possible_success).checked_div(denominator),
        );
        if invalid || result.unknown_weeks > 0 {
            result.return_statistics_unknown = Some(if invalid {
                "invalid_return_range"
            } else {
                "unknown_full_weeks"
            });
            return result;
        }
        let terminal_deficit = minimum.iter().any(|r| *r < -Decimal::ONE);
        let growth_min = if terminal_deficit {
            None
        } else {
            growth(&minimum)
        };
        let growth_max = if terminal_deficit {
            None
        } else {
            growth(&maximum)
        };
        minimum.sort_unstable();
        maximum.sort_unstable();
        result.minimum_return = interval(minimum.first().copied(), maximum.first().copied());
        result.median_return = interval(median(&minimum), median(&maximum));
        result.arithmetic_mean = interval(mean(&minimum), mean(&maximum));
        result.cumulative_return = interval(
            growth_min.and_then(|v| v.checked_sub(Decimal::ONE)),
            growth_max.and_then(|v| v.checked_sub(Decimal::ONE)),
        );
        result.geometric_mean = interval(
            growth_min.and_then(|v| geometric(v, result.full_weeks)),
            growth_max.and_then(|v| geometric(v, result.full_weeks)),
        );
        result.return_statistics_unknown = if terminal_deficit {
            Some("negative_compounding_factor")
        } else if result.minimum_return.is_none()
            || result.median_return.is_none()
            || result.arithmetic_mean.is_none()
            || result.cumulative_return.is_none()
            || result.geometric_mean.is_none()
        {
            Some("decimal_range_or_precision")
        } else {
            None
        };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(value: &str) -> Decimal {
        value.parse().unwrap()
    }

    fn week(low: &str, high: &str) -> WeekLane {
        WeekLane {
            return_fraction: Some(EquityRange {
                minimum: d(low),
                maximum: d(high),
            }),
            status: WeekStatus::Unknown,
        }
    }

    #[test]
    fn flat_week_is_part_of_geometric_mean_and_target_fraction() {
        let rows = [week("0.1", "0.1"), week("0", "0")];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert_eq!(result.arithmetic_mean.unwrap().minimum, d("0.05"));
        assert_eq!(result.median_return.unwrap().minimum, d("0.05"));
        assert_eq!(result.minimum_return.unwrap().maximum, Decimal::ZERO);
        assert_eq!(result.cumulative_return.unwrap().minimum, d("0.1"));
        assert_eq!(
            result.geometric_mean.unwrap().minimum.round_dp(6),
            d("0.048809")
        );
        assert_eq!(result.success_fraction.unwrap().minimum, d("0.5"));
        assert_eq!(
            result.longest_below_target,
            WeekCountRange {
                minimum: 1,
                maximum: 1
            }
        );
        assert!(result.return_statistics_unknown.is_none());
    }

    #[test]
    fn gains_and_losses_compound_instead_of_adding() {
        let rows = [week("0.2", "0.2"), week("-0.2", "-0.2")];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert_eq!(result.arithmetic_mean.unwrap().minimum, Decimal::ZERO);
        assert_eq!(result.cumulative_return.unwrap().minimum, d("-0.04"));
        assert_eq!(
            result.geometric_mean.unwrap().maximum.round_dp(6),
            d("-0.020204")
        );
    }

    #[test]
    fn interval_medians_and_target_streaks_do_not_choose_a_path() {
        let rows = [
            week("-0.1", "0.06"),
            week("0.01", "0.04"),
            week("0.05", "0.2"),
        ];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert_eq!(
            result.median_return.unwrap(),
            EquityRange {
                minimum: d("0.01"),
                maximum: d("0.06")
            }
        );
        assert_eq!(
            result.minimum_return.unwrap(),
            EquityRange {
                minimum: d("-0.1"),
                maximum: d("0.04")
            }
        );
        let success = result.success_fraction.unwrap();
        assert_eq!(success.minimum.round_dp(6), d("0.333333"));
        assert_eq!(success.maximum.round_dp(6), d("0.666667"));
        assert_eq!(
            result.longest_below_target,
            WeekCountRange {
                minimum: 1,
                maximum: 2
            }
        );
        assert_eq!(result.cumulative_return.unwrap().minimum, d("-0.04555"));
        assert_eq!(result.cumulative_return.unwrap().maximum, d("0.32288"));
    }

    #[test]
    fn unknown_full_weeks_keep_denominator_and_make_returns_unknown() {
        let unknown = WeekLane {
            return_fraction: None,
            status: WeekStatus::Unknown,
        };
        let mut partial = week("5", "5");
        partial.status = WeekStatus::Partial;
        let rows = [
            week("0.1", "0.1"),
            week("-0.01", "0.04"),
            unknown,
            week("0", "0"),
            partial,
        ];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert_eq!(
            (result.full_weeks, result.known_weeks, result.unknown_weeks),
            (4, 3, 1)
        );
        assert_eq!(result.return_statistics_unknown, Some("unknown_full_weeks"));
        assert!(
            result.minimum_return.is_none()
                && result.median_return.is_none()
                && result.arithmetic_mean.is_none()
                && result.geometric_mean.is_none()
                && result.cumulative_return.is_none()
        );
        assert_eq!(
            result.success_fraction.unwrap(),
            EquityRange {
                minimum: d("0.25"),
                maximum: d("0.5")
            }
        );
        assert_eq!(
            result.longest_below_target,
            WeekCountRange {
                minimum: 1,
                maximum: 3
            }
        );
        let empty = WeeklyStatistics::from_weeks([partial].iter());
        assert_eq!(empty.full_weeks, 0);
        assert!(empty.success_fraction.is_none());
        assert_eq!(empty.return_statistics_unknown, Some("no_full_weeks"));
    }

    #[test]
    fn zero_growth_and_decimal_overflow_are_not_fabricated() {
        let rows = [week("-1", "-1")];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert_eq!(result.geometric_mean.unwrap().minimum, -Decimal::ONE);
        assert_eq!(result.cumulative_return.unwrap().maximum, -Decimal::ONE);
        let huge = WeekLane {
            return_fraction: Some(EquityRange {
                minimum: Decimal::MAX,
                maximum: Decimal::MAX,
            }),
            status: WeekStatus::AtOrAboveTarget,
        };
        let result = WeeklyStatistics::from_weeks([huge, huge].iter());
        assert_eq!(
            result.return_statistics_unknown,
            Some("decimal_range_or_precision")
        );
        assert!(result.cumulative_return.is_none());
        assert!(result.geometric_mean.is_none());
        assert_eq!(result.success_fraction.unwrap().minimum, Decimal::ONE);
    }

    #[test]
    fn median_does_not_round_each_tiny_endpoint_to_zero() {
        let tiny = d("0.0000000000000000000000000001");
        assert_eq!(median(&[tiny, tiny]), Some(tiny));
        assert_eq!(median(&[Decimal::MAX, Decimal::MAX]), Some(Decimal::MAX));
    }

    #[test]
    fn compounding_underflow_is_not_mislabeled_as_exact_total_loss() {
        let rows = [week(
            "-0.9999999999999999999999999999",
            "-0.9999999999999999999999999999",
        ); 2];
        let result = WeeklyStatistics::from_weeks(rows.iter());
        assert!(result.cumulative_return.is_none());
        assert!(result.geometric_mean.is_none());
        assert_eq!(
            result.return_statistics_unknown,
            Some("decimal_range_or_precision")
        );
    }
}
