use super::{MAX_JOURNAL_BYTES, MAX_LINE_BYTES};
use crate::{
    Error,
    simulation::entity::{
        dataset::DatasetPartition,
        screen_run::{
            FORMAT, HOUR_MS, Scenario, ScreenJournalSeal, ScreenRunSummary, ScreenSealKind,
        },
    },
};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Record {
    Header {
        format: String,
        archive: Value,
        scenario: Box<Scenario>,
    },
    Observation {
        report: Value,
    },
    Resolution {
        report: Value,
    },
    Seal {
        summary: ScreenRunSummary,
        prefix_sha256: String,
    },
}

struct Check {
    next_start: u64,
    end: u64,
    decision_delay: u64,
    cutoff: u64,
    symbol: String,
    pending: Option<(u64, u64)>,
    summary: ScreenRunSummary,
}

fn number(value: &Value) -> Result<u64, Error> {
    value.as_u64().ok_or(Error::ScreenJournalIntegrity)
}

fn boolean(value: &Value) -> Result<bool, Error> {
    value.as_bool().ok_or(Error::ScreenJournalIntegrity)
}

fn start_check(format: &str, archive: &Value, scenario: &Scenario) -> Result<Check, Error> {
    let request = &scenario.request;
    scenario
        .dataset
        .validate()
        .map_err(|_| Error::ScreenJournalIntegrity)?;
    if format != FORMAT
        || archive["model_version"] != "F1-screen-archive-assumed-v1"
        || archive["source_availability"] != "rest_receipt"
        || archive["data_sha256"]
            .as_str()
            .is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        || scenario.dataset.partition == DatasetPartition::SealedControl
        || request.start_ms == 0
        || request.start_ms >= request.end_exclusive_ms
        || !request.start_ms.is_multiple_of(HOUR_MS)
        || !request.end_exclusive_ms.is_multiple_of(HOUR_MS)
        || archive["confirmation_eligible"] != false
        || archive["dataset"]
            != serde_json::to_value(&scenario.dataset).map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["request"]
            != serde_json::to_value(request).map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["entry_scenario"]
            != serde_json::to_value(&scenario.entry_scenario)
                .map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["minute_clock"]
            != serde_json::to_value(&scenario.mode.minute_clock)
                .map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["funding_clock"]
            != serde_json::to_value(&scenario.mode.funding_clock)
                .map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["exit_scenario"]
            != serde_json::to_value(&scenario.mode.exit_scenario)
                .map_err(|_| Error::ScreenJournalIntegrity)?
        || archive["financial_scenario"]
            != serde_json::to_value(&scenario.mode.financial_scenario)
                .map_err(|_| Error::ScreenJournalIntegrity)?
    {
        return Err(Error::ScreenJournalIntegrity);
    }
    Ok(Check {
        next_start: request.start_ms,
        end: request.end_exclusive_ms,
        decision_delay: request.clock.decision_delay_ms,
        cutoff: request.run_as_of_ms,
        symbol: request.symbol.clone(),
        pending: None,
        summary: ScreenRunSummary {
            observations: 0,
            resolutions: 0,
            conditional_openings: 0,
            entry_pending_at_end: false,
            position_unresolved: false,
            first_position_only: true,
            screening_only: true,
            risk_path_verified: false,
            execution_verified: false,
            confirmation_eligible: false,
        },
    })
}

fn check_observation(check: &mut Check, report: &Value) -> Result<(), Error> {
    let row = &report["candidate"]["row"];
    let start = number(&row["expected_start_ms"])?;
    let end = start
        .checked_add(HOUR_MS)
        .ok_or(Error::ScreenJournalIntegrity)?;
    let decision = end
        .checked_add(check.decision_delay)
        .ok_or(Error::ScreenJournalIntegrity)?;
    let pending = boolean(&report["pending"])?;
    let sized = report["sizing"]["disposition"] == "conditional_quantity";
    if check.pending.is_some()
        || start != check.next_start
        || end > check.end
        || row["symbol"] != check.symbol
        || number(&row["expected_end_ms"])? != end
        || number(&row["decision_at_ms"])? != decision
        || decision > check.cutoff
        || report["model_version"] != "F1-screen-archive-position-candidate-assumed-v1"
        || report["confirmation_eligible"] != false
        || row["execution_verified"] != false
        || report["candidate"]["confirmation_eligible"] != false
        || boolean(&report["position_unresolved"])? != check.summary.position_unresolved
        || pending != sized
        || (!report["outcome"].is_null() && report["outcome"]["confirmation_eligible"] != false)
    {
        return Err(Error::ScreenJournalIntegrity);
    }
    if pending {
        let earliest = number(&row["candidate"]["earliest_scenario_fill_ms"])?;
        let deadline = number(&row["candidate"]["entry_deadline_ms"])?;
        if check.summary.position_unresolved || earliest <= decision || earliest >= deadline {
            return Err(Error::ScreenJournalIntegrity);
        }
        check.pending = Some((start, earliest));
    }
    check.next_start = end;
    check.summary.observations = check
        .summary
        .observations
        .checked_add(1)
        .ok_or(Error::ScreenJournalIntegrity)?;
    Ok(())
}

fn check_resolution(check: &mut Check, report: &Value) -> Result<(), Error> {
    let (start, earliest) = check.pending.take().ok_or(Error::ScreenJournalIntegrity)?;
    let entry = &report["entry"]["entry"];
    let row = &report["entry"]["archive_candidate"]["row"];
    let position = report
        .get("position")
        .ok_or(Error::ScreenJournalIntegrity)?;
    let outcome = entry["outcome"]
        .as_str()
        .ok_or(Error::ScreenJournalIntegrity)?;
    if check.summary.position_unresolved
        || earliest > check.cutoff
        || report["model_version"] != "F1-screen-archive-position-assumed-v1"
        || report["confirmation_eligible"] != false
        || entry["execution_verified"] != false
        || report["entry"]["confirmation_eligible"] != false
        || number(&entry["as_of_ms"])? != earliest
        || number(&row["expected_start_ms"])? != start
        || row["symbol"] != check.symbol
        || !matches!(outcome, "conditional" | "skipped" | "unknown")
        || (outcome == "conditional") != !position.is_null()
    {
        return Err(Error::ScreenJournalIntegrity);
    }
    if !position.is_null() {
        if check.summary.conditional_openings != 0
            || number(&position["first_fill_effective_ms"])? != earliest
            || number(&position["first_fill_available_ms"])? != earliest
        {
            return Err(Error::ScreenJournalIntegrity);
        }
        check.summary.conditional_openings = 1;
        check.summary.position_unresolved = true;
    }
    check.summary.resolutions = check
        .summary
        .resolutions
        .checked_add(1)
        .ok_or(Error::ScreenJournalIntegrity)?;
    Ok(())
}

pub(crate) fn verify(path: &Path) -> Result<ScreenJournalSeal, Error> {
    verify_with(path, |_| Ok(()))
}

pub(super) fn verify_with(
    path: &Path,
    mut visit: impl FnMut(&Record) -> Result<(), Error>,
) -> Result<ScreenJournalSeal, Error> {
    let file = File::open(path).map_err(|_| Error::ScreenJournalStorage)?;
    let meta = file.metadata().map_err(|_| Error::ScreenJournalStorage)?;
    if !meta.is_file() || meta.len() > MAX_JOURNAL_BYTES {
        return Err(Error::ScreenJournalLimit);
    }
    let mut source = BufReader::new(file);
    let mut bytes = 0u64;
    let mut digest = Sha256::new();
    let mut check: Option<Check> = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = (&mut source)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| Error::ScreenJournalStorage)?;
        if count > MAX_LINE_BYTES {
            return Err(Error::ScreenJournalLimit);
        }
        if count == 0 || line.last() != Some(&b'\n') {
            return Err(Error::ScreenJournalIntegrity);
        }
        bytes = bytes
            .checked_add(count as u64)
            .filter(|&v| v <= MAX_JOURNAL_BYTES)
            .ok_or(Error::ScreenJournalLimit)?;
        let record: Record =
            serde_json::from_slice(&line).map_err(|_| Error::ScreenJournalIntegrity)?;
        match &record {
            Record::Header {
                format,
                archive,
                scenario,
            } if check.is_none() => {
                check = Some(start_check(format, archive, scenario)?);
            }
            Record::Observation { report } => {
                check_observation(check.as_mut().ok_or(Error::ScreenJournalIntegrity)?, report)?
            }
            Record::Resolution { report } => {
                check_resolution(check.as_mut().ok_or(Error::ScreenJournalIntegrity)?, report)?
            }
            Record::Seal {
                summary,
                prefix_sha256,
            } => {
                let mut check = check.take().ok_or(Error::ScreenJournalIntegrity)?;
                if let Some((_, earliest)) = check.pending {
                    if earliest <= check.cutoff {
                        return Err(Error::ScreenJournalIntegrity);
                    }
                    check.summary.entry_pending_at_end = true;
                }
                if check.next_start != check.end
                    || *summary != check.summary
                    || *prefix_sha256 != hex::encode(digest.finalize())
                    || !source
                        .fill_buf()
                        .map_err(|_| Error::ScreenJournalStorage)?
                        .is_empty()
                {
                    return Err(Error::ScreenJournalIntegrity);
                }
                return Ok(ScreenJournalSeal {
                    kind: ScreenSealKind::Seal,
                    summary: summary.clone(),
                    prefix_sha256: prefix_sha256.clone(),
                });
            }
            _ => return Err(Error::ScreenJournalIntegrity),
        }
        visit(&record)?;
        digest.update(&line);
    }
}
