use super::reader::{Record, verify_with};
use crate::{
    Error,
    simulation::{
        entity::screen::ScreenArchiveOutcomeLane,
        entity::weekly_report::{
            EquityComponents, EquityPoint, EquityRange, EquitySource, FxFile, LaneEquity,
            Observation, ReportState, ScreenWeeklyReport, verify_outcome,
        },
        port::screen_run::ReportSource,
    },
};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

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

fn range(value: &Value) -> Result<EquityRange, Error> {
    let minimum = decimal(required(value, "minimum")?)?;
    let maximum = decimal(required(value, "maximum")?)?;
    if minimum > maximum {
        return Err(Error::ScreenJournalIntegrity);
    }
    Ok(EquityRange { minimum, maximum })
}

fn lane(value: &Value, outcome: &Value, as_of: u64, balance: Decimal) -> Result<LaneEquity, Error> {
    let outcome: ScreenArchiveOutcomeLane =
        serde_json::from_value(outcome.clone()).map_err(|_| Error::ScreenJournalIntegrity)?;
    verify_outcome(&outcome, as_of)?;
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
            components: None,
            conditional_outcome: Some(outcome),
        });
    }
    let equity = range(required(valuation, "equity")?)?;
    let components = EquityComponents {
        gross_pnl: decimal(required(valuation, "gross_pnl")?)?,
        opening_fee: decimal(required(valuation, "opening_fee")?)?,
        closing_fee: decimal(required(valuation, "closing_fee")?)?,
        funding: range(required(valuation, "funding")?)?,
    };
    if !unknown.is_null() || !components.matches_equity(balance, equity)? {
        return Err(Error::ScreenJournalIntegrity);
    }
    Ok(LaneEquity {
        equity: Some(equity),
        unknown: None,
        components: Some(components),
        conditional_outcome: Some(outcome),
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
    let outcome = &report["outcome"];
    let point = if !opened {
        if !financial.is_null() || !outcome.is_null() {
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
            || outcome["model_version"] != "F1-screen-first-conditional-outcome-v1"
            || number(required(outcome, "model_as_of_ms")?)? != as_of
            || outcome["conditional_on_survival"] != true
            || outcome["position_unresolved"] != true
            || outcome["money_applied"] != false
            || outcome["execution_verified"] != false
            || outcome["risk_path_verified"] != false
            || outcome["schedule_verified"] != false
            || outcome["confirmation_eligible"] != false
        {
            return Err(Error::ScreenJournalIntegrity);
        }
        EquityPoint {
            effective_at_ms: at,
            model_as_of_ms: as_of,
            source: EquitySource::ConditionalMarkValuation,
            f1: lane(
                required(financial, "f1")?,
                required(outcome, "f1")?,
                as_of,
                balance,
            )?,
            f2: lane(
                required(financial, "f2")?,
                required(outcome, "f2")?,
                as_of,
                balance,
            )?,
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
    fn read(&self, path: &Path, fx_path: Option<&Path>) -> Result<ScreenWeeklyReport, Error> {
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
        let mut report = state.ok_or(Error::ScreenJournalIntegrity)?.finish(seal)?;
        if let Some(path) = fx_path {
            const LIMIT: u64 = 4 * 1024 * 1024;
            let file = File::open(path).map_err(|_| Error::ReadScenario)?;
            let mut bytes = Vec::new();
            file.take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::ReadScenario)?;
            if bytes.len() as u64 > LIMIT {
                return Err(Error::InvalidReportFx);
            }
            let input: FxFile =
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidReportFx)?;
            report.apply_fx(input, hex::encode(Sha256::digest(&bytes)))?;
        }
        Ok(report)
    }
}
