use super::archive::ArchiveState;
use super::{
    ScreenArchivePositionResolution, ScreenArchiveReport, ScreenArchiveSource, ScreenCash,
    ScreenLatency, ScreenOpenPosition, mark::ArchiveMarkState, screen::adverse_price, size,
};
use crate::{
    Error,
    simulation::entity::{
        decimal_grid::multiply,
        ledger::PositionSide,
        lot_cost::{add, sub},
        protection::{HOLD_MS, channel_crossed},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveExitPriceModel {
    Unpriced,
    ContractCloseReferenceProxy,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveExitScenario {
    pub source_ref: String,
    pub registered_at_ms: u64,
    pub price_model: ScreenArchiveExitPriceModel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveExitReason {
    MarkPath,
    Holding,
    Channel,
    Financial,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveTriggerWindow {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub reason: ScreenArchiveExitReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveExitStatus {
    NoConditionalExit,
    FirstConditionalExit,
    PriorConditionalExit,
    ProfitTargetUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveExitUnpriced {
    TimerPriceUnknown,
    FinancialReferenceUnknown,
    ScenarioUnpriced,
    ProxyPriceInvalid,
    OutsideFrozenPriceOrLimit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveChannelEvidence {
    pub source: ScreenArchiveSource,
    pub close: Decimal,
    pub previous_low: Option<Decimal>,
    pub previous_high: Option<Decimal>,
    pub consecutive_bars: u64,
    pub decision_at_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveExitAction {
    pub window: ScreenArchiveTriggerWindow,
    pub earliest_proxy_fill_ms: u64,
    pub reference_price: Option<Decimal>,
    pub reference_source: Option<ScreenArchiveSource>,
    pub cash: Option<ScreenCash>,
    pub unpriced: Option<ScreenArchiveExitUnpriced>,
    pub execution_proxy: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveExitVariant {
    pub status: ScreenArchiveExitStatus,
    pub first_trigger: Option<ScreenArchiveTriggerWindow>,
    pub action: Option<ScreenArchiveExitAction>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveExitReport {
    pub model_version: &'static str,
    pub scenario: ScreenArchiveExitScenario,
    pub model_as_of_ms: u64,
    pub holding_deadline_ms: u64,
    pub holding_due: bool,
    pub channel: Option<ScreenArchiveChannelEvidence>,
    pub channel_crossed: Option<bool>,
    pub f1: ScreenArchiveExitVariant,
    pub f2: ScreenArchiveExitVariant,
    pub liquidation_unknown: bool,
    pub conditional_on_survival: bool,
    pub ordering_assumption: &'static str,
    pub funding_included: bool,
    pub execution_verified: bool,
    pub risk_path_verified: bool,
    pub confirmation_eligible: bool,
}

fn channel(
    position: &ScreenOpenPosition,
    row: &ScreenArchiveReport,
) -> Result<(Option<ScreenArchiveChannelEvidence>, Option<bool>), Error> {
    let (Some(trend), Some(bar), Some(source)) = (
        row.row.trend.as_ref(),
        row.row.contract.as_ref(),
        row.contract_source.as_ref(),
    ) else {
        return Ok((None, None));
    };
    if trend.symbol != row.row.symbol
        || trend.start_ms != row.row.expected_start_ms
        || trend.effective_at_ms != row.row.expected_end_ms
        || trend.decision_at_ms != row.row.decision_at_ms
        || trend.available_at_ms > trend.decision_at_ms
        || trend.available_at_ms != source.modeled_available_at_ms
        || trend.close_price != bar.close
        || trend.receipt != bar.receipt
    {
        return Err(Error::InvalidScreen);
    }
    let crossed = match (trend.exit_channel_low, trend.exit_channel_high) {
        (Some(low), Some(high)) if trend.consecutive_bars >= 11 && low <= high => Some(
            channel_crossed(position.side, trend.close_price, Some(low), Some(high)),
        ),
        (None, None) => None,
        _ => return Err(Error::InvalidScreen),
    };
    Ok((
        Some(ScreenArchiveChannelEvidence {
            source: source.clone(),
            close: trend.close_price,
            previous_low: trend.exit_channel_low,
            previous_high: trend.exit_channel_high,
            consecutive_bars: trend.consecutive_bars,
            decision_at_ms: trend.decision_at_ms,
        }),
        crossed,
    ))
}

struct Reference {
    price: Decimal,
    source: ScreenArchiveSource,
}

fn action(
    open: &ScreenArchivePositionResolution,
    position: &ScreenOpenPosition,
    scenario: &ScreenArchiveExitScenario,
    reason: ScreenArchiveExitReason,
    decision: u64,
    reference: Option<Reference>,
    latency: ScreenLatency,
) -> Result<ScreenArchiveExitAction, Error> {
    let duration = match latency {
        ScreenLatency::Ms250 => 250,
        ScreenLatency::Ms750 => 750,
        ScreenLatency::Ms2000 => 2_000,
    };
    let fill = decision.checked_add(duration).ok_or(Error::Arithmetic)?;
    let mut result = ScreenArchiveExitAction {
        window: ScreenArchiveTriggerWindow {
            start_ms: decision,
            end_exclusive_ms: fill.checked_add(1).ok_or(Error::Arithmetic)?,
            reason,
        },
        earliest_proxy_fill_ms: fill,
        reference_price: reference.as_ref().map(|r| r.price),
        reference_source: reference.as_ref().map(|r| r.source.clone()),
        cash: None,
        unpriced: None,
        execution_proxy: "no_execution_price_proof",
    };
    let Some(known) = reference else {
        result.unpriced = Some(match reason {
            ScreenArchiveExitReason::Holding => ScreenArchiveExitUnpriced::TimerPriceUnknown,
            ScreenArchiveExitReason::Financial => {
                ScreenArchiveExitUnpriced::FinancialReferenceUnknown
            }
            _ => return Err(Error::InvalidScreen),
        });
        return Ok(result);
    };
    if known.source.record.effective_at_ms > decision
        || known.source.modeled_available_at_ms > decision
    {
        return Err(Error::InvalidScreen);
    }
    let reference = known.price;
    if scenario.price_model == ScreenArchiveExitPriceModel::Unpriced {
        result.unpriced = Some(ScreenArchiveExitUnpriced::ScenarioUnpriced);
        return Ok(result);
    }
    let costs = open
        .sizing
        .candidate
        .costs
        .as_ref()
        .ok_or(Error::InvalidScreen)?;
    let spec = open.sizing.spec.as_ref().ok_or(Error::InvalidScreen)?;
    let lot = open.sizing.selected.as_ref().ok_or(Error::InvalidScreen)?;
    let buy = position.side == PositionSide::Short;
    let proxy = adverse_price(reference, costs.adverse_fraction, costs.tick_size, buy)?;
    if proxy <= Decimal::ZERO {
        result.unpriced = Some(ScreenArchiveExitUnpriced::ProxyPriceInvalid);
        return Ok(result);
    }
    let fraction = Decimal::new(5, 3);
    let limit = multiply(
        reference,
        if buy {
            add(Decimal::ONE, fraction)?
        } else {
            sub(Decimal::ONE, fraction)?
        },
    )?;
    if proxy < spec.minimum_price
        || proxy > spec.maximum_price
        || (buy && proxy > limit)
        || (!buy && proxy < limit)
    {
        result.unpriced = Some(ScreenArchiveExitUnpriced::OutsideFrozenPriceOrLimit);
        return Ok(result);
    }
    let exit = multiply(position.quantity, proxy)?;
    let gross = if buy {
        sub(lot.entry_notional, exit)?
    } else {
        sub(exit, lot.entry_notional)?
    };
    let fee = size::fee(exit, costs.close_fee_rate)?;
    result.cash = Some(ScreenCash {
        proxy_exit_price: proxy,
        gross_pnl: gross,
        opening_fee: lot.open_fee,
        closing_fee: fee,
        pnl_after_fees_before_funding: sub(sub(gross, lot.open_fee)?, fee)?,
    });
    result.execution_proxy = match reason {
        ScreenArchiveExitReason::Holding => {
            "known_pre_timer_contract_close_constant_through_registered_delay_not_quote_or_fill"
        }
        ScreenArchiveExitReason::Channel | ScreenArchiveExitReason::Financial => {
            "known_contract_close_constant_through_registered_delay_not_quote_or_fill"
        }
        _ => return Err(Error::InvalidScreen),
    };
    Ok(result)
}

fn variant(
    prior: Option<ScreenArchiveTriggerWindow>,
    action: Option<&ScreenArchiveExitAction>,
    available: bool,
) -> ScreenArchiveExitVariant {
    if !available {
        return ScreenArchiveExitVariant {
            status: ScreenArchiveExitStatus::ProfitTargetUnavailable,
            first_trigger: prior,
            action: None,
        };
    }
    if let Some(window) = prior {
        return ScreenArchiveExitVariant {
            status: ScreenArchiveExitStatus::PriorConditionalExit,
            first_trigger: Some(window),
            action: None,
        };
    }
    if let Some(action) = action {
        return ScreenArchiveExitVariant {
            status: ScreenArchiveExitStatus::FirstConditionalExit,
            first_trigger: Some(action.window),
            action: Some(action.clone()),
        };
    }
    ScreenArchiveExitVariant {
        status: ScreenArchiveExitStatus::NoConditionalExit,
        first_trigger: None,
        action: None,
    }
}

pub(super) fn holding_due(
    open: &ScreenArchivePositionResolution,
    as_of: u64,
) -> Result<bool, Error> {
    Ok(open
        .position
        .as_ref()
        .ok_or(Error::InvalidScreen)?
        .first_fill_effective_ms
        .checked_add(HOLD_MS)
        .ok_or(Error::Arithmetic)?
        <= as_of)
}

pub(super) fn financial_action(
    open: &ScreenArchivePositionResolution,
    row: &ScreenArchiveReport,
    scenario: &ScreenArchiveExitScenario,
) -> Result<ScreenArchiveExitAction, Error> {
    let p = open.position.as_ref().ok_or(Error::InvalidScreen)?;
    let reference = match (&row.row.contract, &row.contract_source) {
        (Some(bar), Some(source)) => Some(Reference {
            price: bar.close,
            source: source.clone(),
        }),
        (None, None) => None,
        _ => return Err(Error::InvalidScreen),
    };
    action(
        open,
        p,
        scenario,
        ScreenArchiveExitReason::Financial,
        row.row.decision_at_ms,
        reference,
        row.row.latency,
    )
}

pub(super) fn evaluate(
    open: &ScreenArchivePositionResolution,
    row: &ScreenArchiveReport,
    mark: &mut ArchiveMarkState,
    scenario: &ScreenArchiveExitScenario,
    archive: &ArchiveState<'_>,
) -> Result<ScreenArchiveExitReport, Error> {
    let p = open.position.as_ref().ok_or(Error::InvalidScreen)?;
    let hold = p
        .first_fill_effective_ms
        .checked_add(HOLD_MS)
        .ok_or(Error::Arithmetic)?;
    let holding_due = hold <= row.row.decision_at_ms;
    let (channel, crossed) = channel(p, row)?;
    let (prior_f1, prior_f2) = mark.trigger_windows();
    let f2_available = open
        .entry
        .entry
        .entry
        .as_ref()
        .ok_or(Error::InvalidScreen)?
        .f2_profit
        .is_some();
    let need = prior_f1.is_none() || (f2_available && prior_f2.is_none());
    let action = if !need {
        None
    } else if holding_due {
        let projection = archive.holding_reference(hold)?;
        let reference = match (projection.candle, projection.source) {
            (Some(bar), Some(source)) => Some(Reference {
                price: bar.values.close,
                source,
            }),
            (None, None) => None,
            _ => return Err(Error::InvalidScreen),
        };
        Some(action(
            open,
            p,
            scenario,
            ScreenArchiveExitReason::Holding,
            hold,
            reference,
            row.row.latency,
        )?)
    } else if crossed == Some(true) {
        Some(action(
            open,
            p,
            scenario,
            ScreenArchiveExitReason::Channel,
            row.row.decision_at_ms,
            channel.as_ref().map(|c| Reference {
                price: c.close,
                source: c.source.clone(),
            }),
            row.row.latency,
        )?)
    } else {
        None
    };
    let f1 = variant(prior_f1, action.as_ref(), true);
    let f2 = variant(prior_f2, action.as_ref(), f2_available);
    mark.record_timed_exit(
        f1.action.as_ref().map(|a| a.window),
        f2.action.as_ref().map(|a| a.window),
    )?;
    Ok(ScreenArchiveExitReport {
        model_version: "F1-F2-screen-archive-timed-exit-assumed-v1",
        scenario: scenario.clone(),
        model_as_of_ms: row.row.decision_at_ms,
        holding_deadline_ms: hold,
        holding_due,
        channel,
        channel_crossed: crossed,
        f1,
        f2,
        liquidation_unknown: true,
        conditional_on_survival: true,
        ordering_assumption: "earlier_conditional_mark_path_then_earlier_due_holding_then_financial_before_channel_at_same_decision_survival_through_unobserved_path_no_actual_execution_or_liquidation_order_proof",
        funding_included: false,
        execution_verified: false,
        risk_path_verified: false,
        confirmation_eligible: false,
    })
}
