use super::{
    ScreenArchiveExitAction, ScreenArchiveFundingExposure, ScreenArchiveFundingVariant,
    ScreenArchiveMarkReport, ScreenArchiveMarkVariant, ScreenArchiveMarkVariantStatus,
    ScreenArchiveMoneyRange, ScreenArchivePositionObservation, ScreenArchivePositionResolution,
    ScreenArchiveTriggerWindow, ScreenCash, ScreenOpenPosition, ScreenPathOrder,
    ScreenTriggerReason,
};
use crate::{Error, simulation::entity::lot_cost::add};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

const FUZZ_MS: u64 = 5_000;
const ASSUMPTION: &str = "conditional_successful_first_proxy_exit_no_earlier_liquidation_or_other_exit_expected_schedule_only";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveOutcomePath {
    pub path_order: Option<ScreenPathOrder>,
    pub mark_reason: Option<ScreenTriggerReason>,
    pub fee_only_cash: Option<ScreenCash>,
    pub conditional_pnl: Option<ScreenArchiveMoneyRange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveOutcomeLane {
    pub first_trigger: Option<ScreenArchiveTriggerWindow>,
    pub paths: Vec<ScreenArchiveOutcomePath>,
    pub known_funding: ScreenArchiveMoneyRange,
    pub included_settlements: usize,
    pub unknown_settlements: usize,
    pub excluded_before_open: usize,
    pub excluded_after_trigger: usize,
    pub unexpected_relevant: usize,
    pub funding_pending: bool,
    pub funding_clock_missing: bool,
    pub funding_schedule_truncated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveOutcomeReport {
    pub model_version: &'static str,
    pub model_as_of_ms: u64,
    pub f1: ScreenArchiveOutcomeLane,
    pub f2: ScreenArchiveOutcomeLane,
    pub assumption: &'static str,
    pub conditional_on_survival: bool,
    pub position_unresolved: bool,
    pub execution_verified: bool,
    pub risk_path_verified: bool,
    pub schedule_verified: bool,
    pub money_applied: bool,
    pub confirmation_eligible: bool,
}

struct Settlement {
    from: u64,
    through: u64,
    variant: ScreenArchiveFundingVariant,
}

#[derive(Default)]
struct Lane {
    first_trigger: Option<ScreenArchiveTriggerWindow>,
    paths: Vec<ScreenArchiveOutcomePath>,
    settlements: Vec<Settlement>,
}

#[derive(Default)]
pub(super) struct ArchiveOutcomeState {
    f1: Lane,
    f2: Lane,
    unexpected: Vec<u64>,
}

fn claim(
    lane: &mut Lane,
    window: ScreenArchiveTriggerWindow,
    paths: Vec<ScreenArchiveOutcomePath>,
) -> Result<(), Error> {
    if lane.first_trigger.is_some() || paths.is_empty() {
        return Err(Error::InvalidScreen);
    }
    lane.first_trigger = Some(window);
    lane.paths = paths;
    Ok(())
}

fn capture_mark(lane: &mut Lane, variant: &ScreenArchiveMarkVariant) -> Result<(), Error> {
    if variant.status != ScreenArchiveMarkVariantStatus::FirstConditionalTrigger {
        return Ok(());
    }
    let window = variant.first_trigger_window.ok_or(Error::InvalidScreen)?;
    let bar = variant.bar.as_ref().ok_or(Error::InvalidScreen)?;
    if bar.paths.len() != 2 || bar.paths[0].order == bar.paths[1].order {
        return Err(Error::InvalidScreen);
    }
    let paths = bar
        .paths
        .iter()
        .map(|path| {
            Ok(ScreenArchiveOutcomePath {
                path_order: Some(path.order),
                mark_reason: Some(path.trigger.as_ref().ok_or(Error::InvalidScreen)?.reason),
                fee_only_cash: path.cash.clone(),
                conditional_pnl: None,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    claim(lane, window, paths)
}

fn capture_timed(lane: &mut Lane, action: Option<&ScreenArchiveExitAction>) -> Result<(), Error> {
    if let Some(action) = action {
        claim(
            lane,
            action.window,
            vec![ScreenArchiveOutcomePath {
                path_order: None,
                mark_reason: None,
                fee_only_cash: action.cash.clone(),
                conditional_pnl: None,
            }],
        )?;
    }
    Ok(())
}

fn capture_bar(
    state: &mut ArchiveOutcomeState,
    bar: &ScreenArchiveMarkReport,
) -> Result<(), Error> {
    capture_mark(&mut state.f1, &bar.f1)?;
    capture_mark(&mut state.f2, &bar.f2)
}

fn relevant(from: u64, through: u64, position: &ScreenOpenPosition, lane: &Lane) -> bool {
    through >= position.first_fill_effective_ms
        && lane
            .first_trigger
            .is_none_or(|window| from < window.end_exclusive_ms)
}

fn lane_report(
    lane: &Lane,
    open: &ScreenArchivePositionResolution,
    unexpected: &[u64],
    row: &ScreenArchivePositionObservation,
) -> Result<ScreenArchiveOutcomeLane, Error> {
    let position = open.position.as_ref().ok_or(Error::InvalidScreen)?;
    let schedule = open.sizing.funding.as_ref().ok_or(Error::InvalidScreen)?;
    let required_until = lane
        .first_trigger
        .map(|window| {
            window
                .end_exclusive_ms
                .checked_add(FUZZ_MS)
                .ok_or(Error::Arithmetic)
        })
        .transpose()?;
    let scan_until = row
        .funding_clock
        .as_ref()
        .map(|clock| {
            row.candidate
                .row
                .decision_at_ms
                .checked_sub(clock.rate_delay_ms)
                .and_then(|ms| ms.checked_add(1))
                .map(|ms| ms.min(row.candidate.row.expected_end_ms))
                .ok_or(Error::Arithmetic)
        })
        .transpose()?;
    let mut report = ScreenArchiveOutcomeLane {
        first_trigger: lane.first_trigger,
        paths: lane.paths.clone(),
        known_funding: ScreenArchiveMoneyRange {
            minimum: Decimal::ZERO,
            maximum: Decimal::ZERO,
        },
        included_settlements: 0,
        unknown_settlements: 0,
        excluded_before_open: 0,
        excluded_after_trigger: 0,
        unexpected_relevant: unexpected
            .iter()
            .filter(|&&ms| {
                relevant(
                    ms.saturating_sub(FUZZ_MS),
                    ms.saturating_add(FUZZ_MS),
                    position,
                    lane,
                )
            })
            .count(),
        funding_pending: row.next_funding_settlement_ms.is_some_and(|ms| {
            lane.first_trigger
                .is_some_and(|window| ms.saturating_sub(FUZZ_MS) < window.end_exclusive_ms)
        }) || required_until
            .zip(scan_until)
            .is_some_and(|(required, scanned)| scanned < required.min(schedule.until_exclusive_ms)),
        funding_clock_missing: row.funding_clock.is_none(),
        funding_schedule_truncated: required_until
            .is_some_and(|required| required > schedule.until_exclusive_ms),
    };
    for settlement in &lane.settlements {
        if settlement.through < position.first_fill_effective_ms {
            report.excluded_before_open += 1;
            continue;
        }
        if lane
            .first_trigger
            .is_some_and(|window| window.end_exclusive_ms <= settlement.from)
        {
            report.excluded_after_trigger += 1;
            continue;
        }
        if settlement.variant.exposure == ScreenArchiveFundingExposure::BeforeConditionalOpen {
            report.excluded_before_open += 1;
            continue;
        }
        let Some(range) = &settlement.variant.conditional_cash_range else {
            report.unknown_settlements += 1;
            continue;
        };
        let boundary = lane
            .first_trigger
            .is_some_and(|window| window.start_ms <= settlement.through);
        let (minimum, maximum) = if boundary {
            (
                range.minimum.min(Decimal::ZERO),
                range.maximum.max(Decimal::ZERO),
            )
        } else {
            (range.minimum, range.maximum)
        };
        report.known_funding.minimum = add(report.known_funding.minimum, minimum)?;
        report.known_funding.maximum = add(report.known_funding.maximum, maximum)?;
        report.included_settlements += 1;
    }
    if !report.funding_clock_missing
        && !report.funding_schedule_truncated
        && !report.funding_pending
        && report.unknown_settlements == 0
        && report.unexpected_relevant == 0
    {
        for path in &mut report.paths {
            if let Some(cash) = &path.fee_only_cash {
                path.conditional_pnl = Some(ScreenArchiveMoneyRange {
                    minimum: add(
                        cash.pnl_after_fees_before_funding,
                        report.known_funding.minimum,
                    )?,
                    maximum: add(
                        cash.pnl_after_fees_before_funding,
                        report.known_funding.maximum,
                    )?,
                });
            }
        }
    }
    Ok(report)
}

impl ArchiveOutcomeState {
    pub(super) fn observe(
        &mut self,
        open: &ScreenArchivePositionResolution,
        row: &ScreenArchivePositionObservation,
    ) -> Result<ScreenArchiveOutcomeReport, Error> {
        if let Some(bar) = &row.mark_path {
            capture_bar(self, bar)?;
        }
        for bar in &row.minute_mark_paths {
            capture_bar(self, bar)?;
        }
        if let Some(exit) = &row.exit {
            capture_timed(&mut self.f1, exit.f1.action.as_ref())?;
            capture_timed(&mut self.f2, exit.f2.action.as_ref())?;
        }
        if let Some(financial) = &row.financial {
            capture_timed(&mut self.f1, financial.f1.action.as_ref())?;
            capture_timed(&mut self.f2, financial.f2.action.as_ref())?;
        }
        for funding in &row.funding {
            self.f1.settlements.push(Settlement {
                from: funding.inclusion_from_ms,
                through: funding.inclusion_through_ms,
                variant: funding.f1.clone(),
            });
            self.f2.settlements.push(Settlement {
                from: funding.inclusion_from_ms,
                through: funding.inclusion_through_ms,
                variant: funding.f2.clone(),
            });
        }
        self.unexpected.extend(
            row.unexpected_funding
                .iter()
                .map(|funding| funding.settlement_ms),
        );
        Ok(ScreenArchiveOutcomeReport {
            model_version: "F1-screen-first-conditional-outcome-v1",
            model_as_of_ms: row.candidate.row.decision_at_ms,
            f1: lane_report(&self.f1, open, &self.unexpected, row)?,
            f2: lane_report(&self.f2, open, &self.unexpected, row)?,
            assumption: ASSUMPTION,
            conditional_on_survival: true,
            position_unresolved: true,
            execution_verified: false,
            risk_path_verified: false,
            schedule_verified: false,
            money_applied: false,
            confirmation_eligible: false,
        })
    }
}
