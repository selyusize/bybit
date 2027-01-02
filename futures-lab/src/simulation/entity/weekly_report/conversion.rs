use super::expenses::{ExpenseProjection, ExternalExpenseSchedule, RubExhaustion, valid_label};
use super::period::{EquityRange, PeriodKind};
use crate::Error;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FxFile {
    pub format: String,
    pub journal_prefix_sha256: String,
    pub scenarios: Vec<FxScenario>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FxQuote {
    pub source_ref: String,
    pub effective_at_ms: u64,
    pub modeled_available_at_ms: u64,
    #[serde(with = "rust_decimal::serde::str")]
    pub rub_per_usdt: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub fee_fraction: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub fixed_fee_rub: Decimal,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FxSale {
    Fixed { quote: FxQuote },
    AtBoundaries { quotes: Vec<FxQuote> },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FxScenario {
    pub scenario_id: String,
    pub registered_at_ms: u64,
    pub buy: FxQuote,
    pub sell: FxSale,
    pub external_expenses: Option<ExternalExpenseSchedule>,
}

#[derive(Debug, Serialize)]
pub struct RubInitialOutlay {
    pub usdt: Decimal,
    pub gross_rub: Decimal,
    pub fee_rub: Decimal,
    pub spent_rub: Decimal,
}

#[derive(Clone, Debug, Serialize)]
pub struct RubLaneValue {
    pub rub: Option<EquityRange>,
    pub gross_rub: Option<EquityRange>,
    pub conversion_fee_rub: Option<EquityRange>,
    pub fx_effect_rub: Option<EquityRange>,
    pub unknown: Option<&'static str>,
    pub net_after_expenses_rub: Option<EquityRange>,
    pub net_unknown: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RubPoint {
    pub effective_at_ms: u64,
    pub model_as_of_ms: u64,
    pub basis: &'static str,
    pub sell_quote_effective_at_ms: Option<u64>,
    pub expenses: ExpenseProjection,
    pub f1: RubLaneValue,
    pub f2: RubLaneValue,
}

#[derive(Debug, Serialize)]
pub struct RubWeek {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub period: PeriodKind,
    pub opening: RubPoint,
    pub closing: RubPoint,
}

#[derive(Debug, Serialize)]
pub struct RubScenarioReport {
    pub scenario: FxScenario,
    pub initial_outlay: RubInitialOutlay,
    pub weeks: Vec<RubWeek>,
    pub current: RubPoint,
    pub external_costs_included: bool,
    pub actual_external_costs_verified: bool,
    pub f1_exhaustion: RubExhaustion,
    pub f2_exhaustion: RubExhaustion,
    pub tax_status: &'static str,
    pub assumption: &'static str,
    pub declared_registered_no_later_than_start: bool,
    pub actual_fx_verified: bool,
    pub confirmation_eligible: bool,
}

impl FxQuote {
    fn valid(&self, start: u64, cutoff: u64) -> bool {
        valid_label(&self.source_ref)
            && self.effective_at_ms >= start
            && self.effective_at_ms <= self.modeled_available_at_ms
            && self.modeled_available_at_ms <= cutoff
            && self.rub_per_usdt > Decimal::ZERO
            && self.fee_fraction >= Decimal::ZERO
            && self.fee_fraction < Decimal::ONE
            && self.fixed_fee_rub >= Decimal::ZERO
    }

    fn gross_and_fee(&self, usdt: Decimal) -> Option<(Decimal, Decimal)> {
        let gross = usdt.checked_mul(self.rub_per_usdt)?;
        let fee = gross
            .checked_mul(self.fee_fraction)?
            .checked_add(self.fixed_fee_rub)?;
        // A nonzero balance producing an unrepresentably small zero gross
        // is not a known conversion.
        (usdt <= Decimal::ZERO || gross > Decimal::ZERO).then_some((gross, fee))
    }
}

impl FxFile {
    pub(super) fn validate(&self, pin: &str, start: u64, cutoff: u64) -> Result<(), Error> {
        if self.format != "screen-rub-fx-v1"
            || self.journal_prefix_sha256 != pin
            || self.scenarios.is_empty()
            || self.scenarios.len() > 8
        {
            return Err(Error::InvalidReportFx);
        }
        let mut ids = BTreeSet::new();
        for scenario in &self.scenarios {
            if !valid_label(&scenario.scenario_id)
                || !ids.insert(&scenario.scenario_id)
                || scenario.registered_at_ms == 0
                || scenario.registered_at_ms > cutoff
                || !scenario.buy.valid(start, cutoff)
                || scenario.buy.effective_at_ms != start
                || scenario.buy.modeled_available_at_ms != start
            {
                return Err(Error::InvalidReportFx);
            }
            match &scenario.sell {
                FxSale::Fixed { quote } => {
                    if !quote.valid(start, cutoff)
                        || quote.effective_at_ms != start
                        || quote.modeled_available_at_ms != start
                    {
                        return Err(Error::InvalidReportFx);
                    }
                }
                FxSale::AtBoundaries { quotes } => {
                    if quotes.len() > 10_003
                        || quotes.iter().any(|q| !q.valid(start, cutoff))
                        || quotes
                            .windows(2)
                            .any(|p| p[0].effective_at_ms >= p[1].effective_at_ms)
                    {
                        return Err(Error::InvalidReportFx);
                    }
                }
            }
        }
        Ok(())
    }
}

impl FxScenario {
    pub(super) fn outlay(&self, initial: Decimal) -> Result<RubInitialOutlay, Error> {
        let (gross, fee) = self.buy.gross_and_fee(initial).ok_or(Error::Arithmetic)?;
        let spent = gross.checked_add(fee).ok_or(Error::Arithmetic)?;
        Ok(RubInitialOutlay {
            usdt: initial.normalize(),
            gross_rub: gross.normalize(),
            fee_rub: fee.normalize(),
            spent_rub: spent.normalize(),
        })
    }

    fn quote_at(&self, effective: u64, as_of: u64) -> Option<&FxQuote> {
        match &self.sell {
            FxSale::Fixed { quote } => Some(quote),
            FxSale::AtBoundaries { quotes } => quotes
                .binary_search_by_key(&effective, |q| q.effective_at_ms)
                .ok()
                .map(|index| &quotes[index]),
        }
        .filter(|q| q.effective_at_ms <= effective && q.modeled_available_at_ms <= as_of)
    }

    pub(super) fn value(
        &self,
        effective: u64,
        as_of: u64,
        f1: Option<EquityRange>,
        f2: Option<EquityRange>,
    ) -> RubPoint {
        let quote = self.quote_at(effective, as_of);
        RubPoint {
            effective_at_ms: effective,
            model_as_of_ms: as_of,
            basis: "conditional_sale_before_external_costs",
            sell_quote_effective_at_ms: quote.map(|q| q.effective_at_ms),
            expenses: ExpenseProjection::unavailable("expenses_not_projected"),
            f1: sale(f1, quote, self.buy.rub_per_usdt),
            f2: sale(f2, quote, self.buy.rub_per_usdt),
        }
    }
}

impl RubPoint {
    pub(super) fn initial(at: u64, outlay: &RubInitialOutlay) -> Self {
        let lane = RubLaneValue {
            rub: Some(EquityRange::point(outlay.spent_rub)),
            gross_rub: Some(EquityRange::point(outlay.gross_rub)),
            conversion_fee_rub: Some(EquityRange::point(outlay.fee_rub)),
            fx_effect_rub: Some(EquityRange::point(Decimal::ZERO)),
            unknown: None,
            net_after_expenses_rub: None,
            net_unknown: Some("expenses_not_projected"),
        };
        Self {
            effective_at_ms: at,
            model_as_of_ms: at,
            basis: "initial_rub_outlay",
            sell_quote_effective_at_ms: None,
            expenses: ExpenseProjection::unavailable("expenses_not_projected"),
            f1: lane.clone(),
            f2: lane,
        }
    }

    pub(super) fn apply_expenses(
        &mut self,
        expenses: ExpenseProjection,
        f1: &mut RubExhaustion,
        f2: &mut RubExhaustion,
    ) {
        (self.f1.net_after_expenses_rub, self.f1.net_unknown) = f1.adjust(
            self.effective_at_ms,
            self.f1.rub,
            self.f1.unknown,
            &expenses,
        );
        (self.f2.net_after_expenses_rub, self.f2.net_unknown) = f2.adjust(
            self.effective_at_ms,
            self.f2.rub,
            self.f2.unknown,
            &expenses,
        );
        self.expenses = expenses;
    }
}

impl RubLaneValue {
    pub(super) fn unavailable(reason: &'static str) -> Self {
        Self {
            rub: None,
            gross_rub: None,
            conversion_fee_rub: None,
            fx_effect_rub: None,
            unknown: Some(reason),
            net_after_expenses_rub: None,
            net_unknown: Some("expenses_not_projected"),
        }
    }
}

fn normalized_range(a: Decimal, b: Decimal) -> EquityRange {
    EquityRange {
        minimum: a.min(b).normalize(),
        maximum: a.max(b).normalize(),
    }
}

fn sale(equity: Option<EquityRange>, quote: Option<&FxQuote>, buy_rate: Decimal) -> RubLaneValue {
    let Some(equity) = equity else {
        return RubLaneValue::unavailable("usdt_equity_unknown");
    };
    if equity.minimum <= Decimal::ZERO {
        return RubLaneValue::unavailable("nonpositive_usdt_equity_possible");
    }
    let Some(quote) = quote else {
        return RubLaneValue::unavailable("sell_quote_missing_or_unavailable");
    };
    let computed = (|| {
        let (gross_min, fee_min) = quote.gross_and_fee(equity.minimum)?;
        let (gross_max, fee_max) = quote.gross_and_fee(equity.maximum)?;
        let net_min = gross_min.checked_sub(fee_min)?;
        let net_max = gross_max.checked_sub(fee_max)?;
        let delta_rate = quote.rub_per_usdt.checked_sub(buy_rate)?;
        let fx_min = equity.minimum.checked_mul(delta_rate)?;
        let fx_max = equity.maximum.checked_mul(delta_rate)?;
        Some((
            gross_min, gross_max, fee_min, fee_max, net_min, net_max, fx_min, fx_max,
        ))
    })();
    let Some((gross_min, gross_max, fee_min, fee_max, net_min, net_max, fx_min, fx_max)) = computed
    else {
        return RubLaneValue::unavailable("decimal_range_or_precision");
    };
    if net_min < Decimal::ZERO || net_max < net_min {
        return RubLaneValue::unavailable("conversion_cost_exceeds_proceeds_or_precision");
    }
    RubLaneValue {
        rub: Some(normalized_range(net_min, net_max)),
        gross_rub: Some(normalized_range(gross_min, gross_max)),
        conversion_fee_rub: Some(normalized_range(fee_min, fee_max)),
        fx_effect_rub: Some(normalized_range(fx_min, fx_max)),
        unknown: None,
        net_after_expenses_rub: None,
        net_unknown: Some("expenses_not_projected"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote() -> FxQuote {
        FxQuote {
            source_ref: "synthetic".into(),
            effective_at_ms: 10,
            modeled_available_at_ms: 10,
            rub_per_usdt: Decimal::from(100),
            fee_fraction: Decimal::ZERO,
            fixed_fee_rub: Decimal::ZERO,
        }
    }

    #[test]
    fn nonpositive_equity_is_not_a_sellable_amount() {
        let q = quote();
        let value = sale(
            Some(EquityRange {
                minimum: Decimal::ZERO,
                maximum: Decimal::ONE,
            }),
            Some(&q),
            q.rub_per_usdt,
        );
        assert_eq!(value.unknown, Some("nonpositive_usdt_equity_possible"));
        assert!(value.rub.is_none());
        let value = sale(
            Some(EquityRange::point(-Decimal::ONE)),
            Some(&q),
            q.rub_per_usdt,
        );
        assert!(value.rub.is_none());
    }

    #[test]
    fn impossible_decimal_conversion_is_unknown_not_zero_or_infinity() {
        let mut q = quote();
        let value = sale(
            Some(EquityRange::point(Decimal::MAX)),
            Some(&q),
            q.rub_per_usdt,
        );
        assert_eq!(value.unknown, Some("decimal_range_or_precision"));
        q.rub_per_usdt = Decimal::from_parts(1, 0, 0, false, 28);
        let value = sale(
            Some(EquityRange::point(q.rub_per_usdt)),
            Some(&q),
            Decimal::ONE,
        );
        assert_eq!(value.unknown, Some("decimal_range_or_precision"));
    }
}
