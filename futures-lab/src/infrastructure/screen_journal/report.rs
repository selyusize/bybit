use super::reader::{Record, verify_with};
use crate::{
    Error,
    simulation::{
        entity::weekly_report::{
            EquityPoint, EquityRange, EquitySource, LaneEquity, Observation, ReportState,
            ScreenWeeklyReport,
        },
        port::screen_run::ReportSource,
    },
};
use rust_decimal::Decimal;
use serde_json::Value;
use std::path::Path;

pub(crate) struct LocalReportSource;

fn required<'a>(value: &'a Value, field: &str) -> Result<&'a Value, Error> {
    value.get(field).ok_or(Error::ScreenJournalIntegrity)
}

fn number(value: &Value) -> Result<u64, Error> {
    value.as_u64().ok_or(Error::ScreenJournalIntegrity)
}

fn decimal(value: &Value) -> Result<Decimal, Error> {
    Decimal::from_str_exact(value.as_str().ok_or(Error::ScreenJournalIntegrity)?)
        .map_err(|_| Error::ScreenJournalIntegrity)
}

fn choice<'a>(value: &'a Value, choices: &[&str]) -> Result<&'a str, Error> {
    value
        .as_str()
        .filter(|v| choices.contains(v))
        .ok_or(Error::ScreenJournalIntegrity)
}

fn lane(value: &Value) -> Result<LaneEquity, Error> {
    let valuation = required(value, "valuation")?;
    let unknown = required(value, "unknown")?;
    if valuation.is_null() {
        let reason = choice(
            unknown,
            &[
                "prior_conditional_exit",
                "profit_target_unavailable",
                "funding_pending",
                "funding_unresolved",
                "mark_unknown",
                "invalid_valuation_proxy",
            ],
        )?;
        return Ok(LaneEquity {
            equity: None,
            unknown: Some(reason.into()),
        });
    }
    let equity = required(valuation, "equity")?;
    let minimum = decimal(required(equity, "minimum")?)?;
    let maximum = decimal(required(equity, "maximum")?)?;
    if minimum > maximum || !unknown.is_null() {
        return Err(Error::ScreenJournalIntegrity);
    }
    Ok(LaneEquity {
        equity: Some(EquityRange { minimum, maximum }),
        unknown: None,
    })
}

fn market_missing(candidate: &Value, source: &str, unknown: &str) -> Result<bool, Error> {
    let source = required(candidate, source)?;
    let unknown = required(candidate, unknown)?;
    if source.is_null() {
        choice(
            unknown,
            &["missing_from_snapshot", "modeled_unavailable", "excluded"],
        )?;
        Ok(true)
    } else if source.is_object() && unknown.is_null() {
        Ok(false)
    } else {
        Err(Error::ScreenJournalIntegrity)
    }
}

fn projection(
    report: &Value,
    account: &Value,
    scenario: &Value,
    balance: Decimal,
) -> Result<Observation, Error> {
    if required(report, "account")? != account {
        return Err(Error::ScreenJournalIntegrity);
    }
    let candidate = required(report, "candidate")?;
    let row = required(candidate, "row")?;
    let at = number(required(row, "expected_end_ms")?)?;
    let as_of = number(required(row, "decision_at_ms")?)?;
    let opened = report["position_unresolved"]
        .as_bool()
        .ok_or(Error::ScreenJournalIntegrity)?;
    let missing_market = market_missing(candidate, "contract_source", "contract_unknown")?
        | market_missing(candidate, "mark_source", "mark_unknown")?;
    let mut reasons = Vec::new();
    let mut uncertain_decision = false;
    let skip = required(row, "skip")?;
    if !skip.is_null() {
        let reason = choice(
            required(skip, "reason")?,
            &[
                "contract_unknown",
                "trend",
                "latency_expired",
                "mark_unknown",
                "missing_costs",
                "invalid_stop",
                "stop_crossed",
            ],
        )?;
        if reason == "trend" {
            let trend = choice(
                required(skip, "trend")?,
                &[
                    "unconfirmed",
                    "warmup",
                    "gap",
                    "duplicate",
                    "late",
                    "conflict",
                    "conflict_blocked",
                    "zero_volatility",
                    "equality",
                    "inside_channel",
                    "exposure_blocked",
                    "expired",
                    "candidate",
                ],
            )?;
            reasons.push(format!("trend:{trend}"));
            uncertain_decision |= matches!(
                trend,
                "unconfirmed" | "gap" | "duplicate" | "late" | "conflict" | "conflict_blocked"
            );
        } else {
            reasons.push(format!("candidate:{reason}"));
            uncertain_decision |= matches!(
                reason,
                "contract_unknown" | "mark_unknown" | "missing_costs" | "invalid_stop"
            );
        }
    }
    let sizing = required(report, "sizing")?;
    if !sizing.is_null() {
        let disposition = choice(
            required(sizing, "disposition")?,
            &["conditional_quantity", "skip_size", "unknown"],
        )?;
        if disposition == "unknown" {
            uncertain_decision = true;
            let reason = choice(
                required(sizing, "unknown")?,
                &[
                    "spec_unavailable",
                    "capital_unavailable",
                    "costs_unavailable",
                    "fee_terms",
                    "tier_terms",
                    "tier_schedule_changes",
                    "funding_terms",
                    "fee_mismatch",
                    "unsupported_price_model",
                    "unsupported_margin_model",
                    "tier_coverage",
                    "grid_limit",
                ],
            )?;
            reasons.push(format!("sizing_unknown:{reason}"));
        } else if disposition == "skip_size" {
            reasons.push("sizing:skip_size".into());
        }
    }
    let financial = &report["financial"];
    let point = if !opened {
        if !financial.is_null() {
            return Err(Error::ScreenJournalIntegrity);
        }
        EquityPoint::flat(at, as_of, balance, EquitySource::AssumedFlat)
    } else {
        if financial["model_version"] != "F1-F2-screen-archive-financial-sampled-assumed-v1"
            || required(financial, "scenario")? != scenario
            || decimal(required(financial, "initial_balance")?)? != balance
            || number(required(financial, "effective_at_ms")?)? != at
            || number(required(financial, "model_as_of_ms")?)? != as_of
            || financial["conditional_on_survival"] != true
            || financial["money_applied"] != false
            || financial["risk_path_verified"] != false
            || financial["confirmation_eligible"] != false
        {
            return Err(Error::ScreenJournalIntegrity);
        }
        EquityPoint {
            effective_at_ms: at,
            model_as_of_ms: as_of,
            source: EquitySource::ConditionalMarkValuation,
            f1: lane(required(financial, "f1")?)?,
            f2: lane(required(financial, "f2")?)?,
        }
    };
    Ok(Observation {
        point,
        missing_market,
        uncertain_decision,
        reasons,
    })
}

impl ReportSource for LocalReportSource {
    fn read(&self, path: &Path) -> Result<ScreenWeeklyReport, Error> {
        let mut state = None;
        let mut account = Value::Null;
        let mut financial_scenario = Value::Null;
        let mut balance = Decimal::ZERO;
        let seal = verify_with(path, |record| {
            match record {
                Record::Header { scenario, .. } => {
                    balance = scenario.account.initial_balance;
                    account = serde_json::to_value(&scenario.account)
                        .map_err(|_| Error::ScreenJournalIntegrity)?;
                    financial_scenario = serde_json::to_value(&scenario.mode.financial_scenario)
                        .map_err(|_| Error::ScreenJournalIntegrity)?;
                    state = Some(ReportState::new(scenario)?);
                }
                Record::Observation { report } => {
                    let point = projection(report, &account, &financial_scenario, balance)?;
                    state
                        .as_mut()
                        .ok_or(Error::ScreenJournalIntegrity)?
                        .observe(point)?;
                }
                Record::Resolution { report } => {
                    if required(report, "account")? != &account {
                        return Err(Error::ScreenJournalIntegrity);
                    }
                    let entry = &report["entry"]["entry"];
                    state
                        .as_mut()
                        .ok_or(Error::ScreenJournalIntegrity)?
                        .resolution(
                            number(required(entry, "as_of_ms")?)?,
                            !required(report, "position")?.is_null(),
                            entry["outcome"] == "unknown",
                        )?;
                }
                Record::Seal { .. } => return Err(Error::ScreenJournalIntegrity),
            }
            Ok(())
        })?;
        state.ok_or(Error::ScreenJournalIntegrity)?.finish(seal)
    }
}
