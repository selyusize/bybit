use super::{
    FoldOpeningResolution, FoldReductionIntent, ScreenArchiveExitPriceModel, ScreenArchiveReport,
    ScreenArchiveSource, ScreenCash, screen, size,
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        ledger::PositionSide,
        lot_cost::{add, sub},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoldReductionPricingScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub price_model: ScreenArchiveExitPriceModel,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldReductionReference {
    pub price: Decimal,
    pub source: ScreenArchiveSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldReductionOutcome {
    Pending,
    Conditional,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldReductionResolutionUnknown {
    Expired,
    ContractReferenceUnavailable,
    ProxyPriceInvalid,
    OutsideFrozenPriceOrLimit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldReductionFill {
    pub quantity: Decimal,
    pub modeled_effective_ms: u64,
    pub model_available_ms: u64,
    pub conditional_remaining_quantity: Decimal,
    pub cash: ScreenCash,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldReductionResolution {
    pub model_version: &'static str,
    pub scenario: FoldReductionPricingScenario,
    pub intent: FoldReductionIntent,
    pub as_of_ms: u64,
    pub deadline_ms: u64,
    pub reference: Option<FoldReductionReference>,
    pub outcome: FoldReductionOutcome,
    pub unknown: Option<FoldReductionResolutionUnknown>,
    pub fill: Option<FoldReductionFill>,
    pub assumption: &'static str,
    pub conditional_on_survival: bool,
    pub reconciled: bool,
    pub execution_verified: bool,
    pub funding_included: bool,
    pub risk_path_verified: bool,
    pub money_applied: bool,
    pub confirmation_eligible: bool,
}

pub(super) struct ReductionPriceState {
    scenario: FoldReductionPricingScenario,
    reference: Option<FoldReductionReference>,
    last_time_ms: Option<u64>,
    terminal: Option<FoldReductionResolution>,
}

impl ReductionPriceState {
    pub(super) fn new(scenario: FoldReductionPricingScenario, cutoff: u64) -> Result<Self, Error> {
        if !screen::receipt(&scenario.source_ref)
            || scenario.registered_at_ms == 0
            || scenario.registered_at_ms > cutoff
            || scenario.price_model != ScreenArchiveExitPriceModel::ContractCloseReferenceProxy
        {
            return Err(Error::InvalidScreen);
        }
        Ok(Self {
            scenario,
            reference: None,
            last_time_ms: None,
            terminal: None,
        })
    }

    pub(super) fn freeze(
        &mut self,
        intent: &FoldReductionIntent,
        archive: &ScreenArchiveReport,
    ) -> Result<(), Error> {
        if self.last_time_ms.is_some() || archive.row.decision_at_ms != intent.observed_at_ms {
            return Err(Error::InvalidScreen);
        }
        self.reference = match (
            &archive.row.contract,
            &archive.contract_source,
            archive.contract_unknown,
        ) {
            (Some(bar), Some(source), None)
                if bar.start_ms == archive.row.expected_start_ms
                    && bar.effective_at_ms == archive.row.expected_end_ms
                    && source.record.start_ms == bar.start_ms
                    && source.record.effective_at_ms == bar.effective_at_ms
                    && source.modeled_available_at_ms == bar.available_at_ms
                    && bar.available_at_ms <= intent.observed_at_ms
                    && bar.close > Decimal::ZERO =>
            {
                Some(FoldReductionReference {
                    price: bar.close,
                    source: source.clone(),
                })
            }
            (None, None, Some(_)) => None,
            _ => return Err(Error::InvalidScreen),
        };
        self.last_time_ms = Some(intent.observed_at_ms);
        Ok(())
    }

    pub(super) fn requires_resolution(&self) -> bool {
        self.last_time_ms.is_some() && self.terminal.is_none()
    }

    pub(super) fn terminal(&self) -> Option<&FoldReductionResolution> {
        self.terminal.as_ref()
    }

    pub(super) fn resolve(
        &mut self,
        open: &FoldOpeningResolution,
        intent: &FoldReductionIntent,
        as_of_ms: u64,
        max_latency_ms: u64,
    ) -> Result<FoldReductionResolution, Error> {
        let last = self.last_time_ms.ok_or(Error::InvalidScreen)?;
        if as_of_ms < last || self.terminal.is_some() {
            return Err(Error::InvalidScreen);
        }
        let deadline_ms = intent
            .observed_at_ms
            .checked_add(max_latency_ms)
            .ok_or(Error::Arithmetic)?;
        let mut report = FoldReductionResolution {
            model_version: "F1-fold-reduction-price-v1",
            scenario: self.scenario.clone(),
            intent: intent.clone(),
            deadline_ms,
            as_of_ms,
            reference: self.reference.clone(),
            outcome: FoldReductionOutcome::Pending,
            unknown: None,
            fill: None,
            assumption: "contract_close_known_at_decision_constant_through_delay_not_quote_or_verified_fill",
            conditional_on_survival: true,
            reconciled: false,
            execution_verified: false,
            funding_included: false,
            risk_path_verified: false,
            money_applied: false,
            confirmation_eligible: false,
        };
        if as_of_ms > deadline_ms {
            report.unknown = Some(FoldReductionResolutionUnknown::Expired);
        } else if as_of_ms >= intent.earliest_model_action_ms {
            match &self.reference {
                None => {
                    report.unknown =
                        Some(FoldReductionResolutionUnknown::ContractReferenceUnavailable)
                }
                Some(reference) => match price_fill(open, intent, reference.price, as_of_ms)? {
                    Ok(fill) => {
                        report.fill = Some(fill);
                        report.outcome = FoldReductionOutcome::Conditional;
                    }
                    Err(reason) => report.unknown = Some(reason),
                },
            }
        }
        if report.unknown.is_some() {
            report.outcome = FoldReductionOutcome::Unknown;
        }
        self.last_time_ms = Some(as_of_ms);
        if report.outcome != FoldReductionOutcome::Pending {
            self.terminal = Some(report.clone());
        }
        Ok(report)
    }
}

fn price_fill(
    open: &FoldOpeningResolution,
    intent: &FoldReductionIntent,
    reference: Decimal,
    as_of_ms: u64,
) -> Result<Result<FoldReductionFill, FoldReductionResolutionUnknown>, Error> {
    let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
    let lot = open.sizing.selected.as_ref().ok_or(Error::InvalidScreen)?;
    let spec = open.sizing.spec.as_ref().ok_or(Error::InvalidScreen)?;
    let costs = open
        .sizing
        .candidate
        .costs
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    if !intent.reduce_only
        || intent.quantity != position.quantity
        || intent.quantity != lot.quantity
        || intent.stop != position.stop
        || intent.signal_close_ms != position.signal_effective_ms
    {
        return Err(Error::InvalidScreen);
    }
    let buy = position.side == PositionSide::Short;
    let proxy = screen::adverse_price(reference, costs.adverse_fraction, costs.tick_size, buy)?;
    if proxy <= Decimal::ZERO {
        return Ok(Err(FoldReductionResolutionUnknown::ProxyPriceInvalid));
    }
    let limit = multiply(
        reference,
        if buy {
            add(Decimal::ONE, Decimal::new(5, 3))?
        } else {
            sub(Decimal::ONE, Decimal::new(5, 3))?
        },
    )?;
    if proxy < spec.minimum_price
        || proxy > spec.maximum_price
        || (buy && proxy > limit)
        || (!buy && proxy < limit)
    {
        return Ok(Err(
            FoldReductionResolutionUnknown::OutsideFrozenPriceOrLimit,
        ));
    }
    let exit = multiply(intent.quantity, proxy)?;
    let gross = if buy {
        sub(lot.entry_notional, exit)?
    } else {
        sub(exit, lot.entry_notional)?
    };
    let fee = size::fee(exit, costs.close_fee_rate)?;
    Ok(Ok(FoldReductionFill {
        quantity: intent.quantity,
        modeled_effective_ms: intent.earliest_model_action_ms,
        model_available_ms: as_of_ms,
        conditional_remaining_quantity: sub(position.quantity, intent.quantity)?,
        cash: ScreenCash {
            proxy_exit_price: proxy,
            gross_pnl: gross,
            opening_fee: lot.open_fee,
            closing_fee: fee,
            pnl_after_fees_before_funding: sub(sub(gross, lot.open_fee)?, fee)?,
        },
    }))
}
