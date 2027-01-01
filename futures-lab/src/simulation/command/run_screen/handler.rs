use super::Command;
use crate::{
    Error,
    simulation::{
        entity::{
            screen::{ArchivePositionState, ScreenArchivePositionInput, ScreenEntryOutcome},
            screen_run::{FORMAT, HOUR_MS, Row, ScreenJournalSeal, ScreenRunSummary},
            trading_terms::TradingTerms,
        },
        port::screen_run::Journal,
    },
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle<J: Journal>(
        &self,
        command: Command<'_, J>,
    ) -> Result<ScreenJournalSeal, Error> {
        let Command {
            dataset,
            scenario,
            mut journal,
        } = command;
        if dataset.reference() != &scenario.dataset {
            return Err(Error::InvalidScreen);
        }
        let mut terms = TradingTerms::new(&scenario.request.symbol)?;
        for fee in &scenario.fees {
            terms.append_fee(fee.clone())?;
        }
        for tier in &scenario.tiers {
            terms.append_tier(tier.clone())?;
        }
        for interval in &scenario.intervals {
            terms.append_interval(interval.clone())?;
        }
        let mut state = ArchivePositionState::new(
            dataset,
            scenario.request.clone(),
            scenario.entry_scenario.clone(),
            scenario.account.clone(),
            scenario.mode.minute_clock.clone(),
            Some(scenario.mode.funding_clock.clone()),
            Some(scenario.mode.exit_scenario.clone()),
        )?
        .with_financial_scenario(scenario.mode.financial_scenario.clone())?;
        journal.append(Row::Header {
            format: FORMAT,
            archive: state.header(),
            scenario,
        })?;
        let mut summary = ScreenRunSummary {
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
        };
        for start in
            (scenario.request.start_ms..scenario.request.end_exclusive_ms).step_by(HOUR_MS as usize)
        {
            let row = state.observe(ScreenArchivePositionInput {
                expected_start_ms: start,
                costs: scenario.costs.as_ref(),
                spec: scenario.spec.as_ref(),
                terms: &terms,
            })?;
            let pending_at = if row.pending {
                Some(
                    row.candidate
                        .row
                        .candidate
                        .as_ref()
                        .ok_or(Error::InvalidScreen)?
                        .earliest_scenario_fill_ms,
                )
            } else {
                None
            };
            journal.append(Row::Observation { report: &row })?;
            summary.observations = summary
                .observations
                .checked_add(1)
                .ok_or(Error::Arithmetic)?;
            if let Some(at) = pending_at {
                if at > scenario.request.run_as_of_ms {
                    if row.candidate.row.expected_end_ms != scenario.request.end_exclusive_ms {
                        return Err(Error::InvalidScreen);
                    }
                    summary.entry_pending_at_end = true;
                    break;
                }
                let resolution = state.resolve(at)?;
                if resolution.entry.entry.outcome == ScreenEntryOutcome::Pending {
                    return Err(Error::InvalidScreen);
                }
                if resolution.position.is_some() {
                    if summary.conditional_openings != 0 {
                        return Err(Error::InvalidScreen);
                    }
                    summary.conditional_openings = 1;
                }
                journal.append(Row::Resolution {
                    report: &resolution,
                })?;
                summary.resolutions = summary
                    .resolutions
                    .checked_add(1)
                    .ok_or(Error::Arithmetic)?;
            }
        }
        summary.position_unresolved = state.open_position().is_some();
        journal.seal(summary)
    }
}
