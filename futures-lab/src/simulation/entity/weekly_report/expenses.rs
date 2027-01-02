use super::period::EquityRange;
use crate::Error;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ExpenseCurrency {
    Rub,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalExpense {
    pub expense_id: String,
    pub source_ref: String,
    pub allocation_method: String,
    pub currency: ExpenseCurrency,
    #[serde(with = "rust_decimal::serde::str")]
    pub amount_rub: Decimal,
    pub effective_at_ms: u64,
    pub modeled_available_at_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalExpenseSchedule {
    pub source_ref: String,
    pub covered_from_ms: u64,
    pub covered_through_exclusive_ms: u64,
    pub modeled_available_at_ms: u64,
    pub entries: Vec<ExternalExpense>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExpenseProjection {
    pub cumulative_rub: Option<Decimal>,
    pub included_count: Option<u64>,
    pub unknown: Option<&'static str>,
}

impl ExpenseProjection {
    pub(super) fn unavailable(reason: &'static str) -> Self {
        Self {
            cumulative_rub: None,
            included_count: None,
            unknown: Some(reason),
        }
    }
}

struct ExpensePrefix {
    effective_at_ms: u64,
    available_through_ms: u64,
    cumulative_rub: Decimal,
}

pub(super) struct ExpenseBook<'a> {
    schedule: Option<&'a ExternalExpenseSchedule>,
    prefix: Vec<ExpensePrefix>,
}

pub(super) fn valid_label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

impl<'a> ExpenseBook<'a> {
    pub(super) fn new(
        schedule: Option<&'a ExternalExpenseSchedule>,
        start: u64,
        cutoff: u64,
    ) -> Result<Self, Error> {
        let mut prefix = Vec::new();
        if let Some(schedule) = schedule {
            if !valid_label(&schedule.source_ref)
                || schedule.covered_from_ms != start
                || schedule.covered_through_exclusive_ms <= start
                || schedule.covered_through_exclusive_ms > cutoff
                || schedule.modeled_available_at_ms == 0
                || schedule.modeled_available_at_ms > cutoff
                || schedule.entries.len() > 10_003
            {
                return Err(Error::InvalidReportExpenses);
            }
            let mut ids = BTreeSet::new();
            for entry in &schedule.entries {
                if !valid_label(&entry.expense_id)
                    || !ids.insert(&entry.expense_id)
                    || !valid_label(&entry.source_ref)
                    || !valid_label(&entry.allocation_method)
                    || entry.amount_rub <= Decimal::ZERO
                    || entry.amount_rub.normalize().scale() > 2
                    || entry.effective_at_ms < start
                    || entry.effective_at_ms >= schedule.covered_through_exclusive_ms
                    || entry.modeled_available_at_ms == 0
                    || entry.modeled_available_at_ms > cutoff
                {
                    return Err(Error::InvalidReportExpenses);
                }
            }
            let mut entries: Vec<_> = schedule.entries.iter().collect();
            entries.sort_unstable_by(|a, b| {
                (a.effective_at_ms, &a.expense_id).cmp(&(b.effective_at_ms, &b.expense_id))
            });
            let mut total = Decimal::ZERO;
            let mut available_through = 0u64;
            for entry in entries {
                let amount = entry.amount_rub;
                let next = total
                    .checked_add(amount)
                    .filter(|sum| {
                        sum.checked_sub(total) == Some(amount)
                            && sum.checked_sub(amount) == Some(total)
                    })
                    .ok_or(Error::Arithmetic)?;
                total = next;
                available_through = available_through.max(entry.modeled_available_at_ms);
                prefix.push(ExpensePrefix {
                    effective_at_ms: entry.effective_at_ms,
                    available_through_ms: available_through,
                    cumulative_rub: total.normalize(),
                });
            }
        }
        Ok(Self { schedule, prefix })
    }

    pub(super) fn at(&self, effective_at_ms: u64, as_of_ms: u64) -> ExpenseProjection {
        let Some(schedule) = self.schedule else {
            return ExpenseProjection::unavailable("expenses_not_registered");
        };
        if effective_at_ms < schedule.covered_from_ms
            || effective_at_ms > schedule.covered_through_exclusive_ms
        {
            return ExpenseProjection::unavailable("expense_coverage_incomplete");
        }
        if schedule.modeled_available_at_ms > as_of_ms {
            return ExpenseProjection::unavailable("expense_coverage_not_available");
        }
        let count = self
            .prefix
            .partition_point(|entry| entry.effective_at_ms < effective_at_ms);
        let cumulative = if count == 0 {
            Decimal::ZERO
        } else {
            let entry = &self.prefix[count - 1];
            if entry.available_through_ms > as_of_ms {
                return ExpenseProjection::unavailable("due_expense_not_available");
            }
            entry.cumulative_rub
        };
        ExpenseProjection {
            cumulative_rub: Some(cumulative),
            included_count: Some(count as u64),
            unknown: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct RubExhaustion {
    pub possible_at_ms: Option<u64>,
    pub definite_at_ms: Option<u64>,
}

impl RubExhaustion {
    pub(super) fn adjust(
        &mut self,
        at: u64,
        raw: Option<EquityRange>,
        raw_unknown: Option<&'static str>,
        expense: &ExpenseProjection,
    ) -> (Option<EquityRange>, Option<&'static str>) {
        if self.possible_at_ms.is_some() {
            return (None, Some("prior_possible_rub_capital_exhaustion"));
        }
        let Some(cost) = expense.cumulative_rub else {
            return (None, expense.unknown.or(Some("expenses_unknown")));
        };
        let Some(raw) = raw else {
            return (None, raw_unknown.or(Some("conversion_unknown")));
        };
        let (Some(minimum), Some(maximum)) =
            (raw.minimum.checked_sub(cost), raw.maximum.checked_sub(cost))
        else {
            return (None, Some("decimal_range_or_precision"));
        };
        if minimum > maximum {
            return (None, Some("decimal_range_or_precision"));
        }
        if minimum <= Decimal::ZERO {
            self.possible_at_ms = Some(at);
        }
        if maximum <= Decimal::ZERO {
            self.definite_at_ms = Some(at);
        }
        (
            Some(EquityRange {
                minimum: minimum.normalize(),
                maximum: maximum.normalize(),
            }),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_exhaustion_is_sticky_and_does_not_invent_definite_loss() {
        let mut state = RubExhaustion::default();
        let expense = ExpenseProjection {
            cumulative_rub: Some(Decimal::from(100)),
            included_count: Some(1),
            unknown: None,
        };
        let (net, unknown) = state.adjust(
            10,
            Some(EquityRange {
                minimum: Decimal::from(90),
                maximum: Decimal::from(120),
            }),
            None,
            &expense,
        );
        assert!(unknown.is_none());
        assert_eq!(net.unwrap().minimum, Decimal::from(-10));
        assert_eq!(state.possible_at_ms, Some(10));
        assert_eq!(state.definite_at_ms, None);
        let (net, unknown) = state.adjust(
            20,
            Some(EquityRange::point(Decimal::from(1000))),
            None,
            &expense,
        );
        assert!(net.is_none());
        assert_eq!(unknown, Some("prior_possible_rub_capital_exhaustion"));
        assert_eq!(state.possible_at_ms, Some(10));
    }
}
