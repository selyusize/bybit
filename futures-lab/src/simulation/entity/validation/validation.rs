use crate::{
    Error,
    simulation::entity::{
        dataset::{DatasetPartition, DatasetRef},
        protection::{ENTRY_MS, HOLD_MS},
    },
};
use rust_decimal::Decimal;
use serde::Serialize;

const HOUR_MS: u64 = 3_600_000;
const MAX_REGISTERED_CLOSE_LATENCY_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct FoldWindow {
    pub partition: DatasetPartition,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub entry_end_exclusive_ms: u64,
    pub holding_limit_ms: u64,
    pub max_close_latency_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct FoldEntryTiming {
    pub signal_close_ms: u64,
    pub decision_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoldEntryDecision {
    EligibleTimingOnly,
    WarmupOnly,
    OutsideFold,
    Expired,
    Embargo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct FoldTimestamp {
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct FoldExitTiming {
    pub last_fill: FoldTimestamp,
    pub reconciled_at_ms: u64,
    pub outcome_available_at_ms: u64,
    pub remaining_quantity: Decimal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct FoldOutcomeTiming {
    pub entry: FoldEntryTiming,
    pub first_fill: FoldTimestamp,
    pub exit: Option<FoldExitTiming>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", content = "entry_reason", rename_all = "snake_case")]
pub enum FoldOutcomeDecision {
    IncludedTimingOnly,
    ExcludedEntry(FoldEntryDecision),
    ExcludedCrossesBoundary,
    ExcludedUnresolved,
}

#[derive(Debug)]
pub struct SelectionFold {
    window: FoldWindow,
}

impl SelectionFold {
    pub fn new(partition: DatasetPartition) -> Result<Self, Error> {
        if partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        let (start_ms, end_exclusive_ms) = partition.bounds();
        let entry_end_exclusive_ms = end_exclusive_ms
            .checked_sub(HOLD_MS)
            .and_then(|v| v.checked_sub(MAX_REGISTERED_CLOSE_LATENCY_MS))
            .filter(|&v| v > start_ms)
            .ok_or(Error::InvalidValidationTiming)?;
        Ok(Self {
            window: FoldWindow {
                partition,
                start_ms,
                end_exclusive_ms,
                entry_end_exclusive_ms,
                holding_limit_ms: HOLD_MS,
                max_close_latency_ms: MAX_REGISTERED_CLOSE_LATENCY_MS,
            },
        })
    }

    pub fn window(&self) -> FoldWindow {
        self.window
    }

    pub(crate) fn require_dataset(&self, reference: &DatasetRef) -> Result<(), Error> {
        if reference.partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        if reference.partition != self.window.partition {
            return Err(Error::ValidationFoldMismatch);
        }
        reference.validate()
    }

    pub(crate) fn require_warmup_dataset(&self, reference: &DatasetRef) -> Result<(), Error> {
        if reference.partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        let predecessor = match self.window.partition {
            DatasetPartition::Validation1 => DatasetPartition::Preparation,
            DatasetPartition::Validation2 => DatasetPartition::Validation1,
            _ => return Err(Error::ValidationFoldMismatch),
        };
        if reference.partition != predecessor {
            return Err(Error::ValidationFoldMismatch);
        }
        reference.validate()
    }

    pub fn assess_entry(&self, timing: FoldEntryTiming) -> Result<FoldEntryDecision, Error> {
        if timing.signal_close_ms == 0
            || !timing.signal_close_ms.is_multiple_of(HOUR_MS)
            || timing.decision_at_ms < timing.signal_close_ms
        {
            return Err(Error::InvalidValidationTiming);
        }
        let deadline = timing
            .signal_close_ms
            .checked_add(ENTRY_MS)
            .ok_or(Error::InvalidValidationTiming)?;
        if timing.signal_close_ms >= self.window.end_exclusive_ms
            || timing.decision_at_ms >= self.window.end_exclusive_ms
        {
            return Ok(FoldEntryDecision::OutsideFold);
        }
        if timing.signal_close_ms <= self.window.start_ms {
            return Ok(FoldEntryDecision::WarmupOnly);
        }
        if timing.decision_at_ms >= deadline {
            return Ok(FoldEntryDecision::Expired);
        }
        // Every admissible fill must be strictly before the embargo, even
        // if the decision occurs before the last allowed fill instant.
        if deadline > self.window.entry_end_exclusive_ms {
            return Ok(FoldEntryDecision::Embargo);
        }
        Ok(FoldEntryDecision::EligibleTimingOnly)
    }

    pub fn assess_outcome(&self, timing: FoldOutcomeTiming) -> Result<FoldOutcomeDecision, Error> {
        let entry = self.assess_entry(timing.entry)?;
        if entry != FoldEntryDecision::EligibleTimingOnly {
            return Ok(FoldOutcomeDecision::ExcludedEntry(entry));
        }
        let first = timing.first_fill;
        if first.effective_at_ms < timing.entry.decision_at_ms
            || first.available_at_ms < first.effective_at_ms
        {
            return Err(Error::InvalidValidationTiming);
        }
        if first.effective_at_ms >= timing.entry.signal_close_ms + ENTRY_MS {
            return Ok(FoldOutcomeDecision::ExcludedEntry(
                FoldEntryDecision::Expired,
            ));
        }
        if first.available_at_ms >= self.window.end_exclusive_ms {
            return Ok(FoldOutcomeDecision::ExcludedCrossesBoundary);
        }
        let Some(exit) = timing.exit else {
            return Ok(FoldOutcomeDecision::ExcludedUnresolved);
        };
        if exit.remaining_quantity < Decimal::ZERO
            || exit.last_fill.effective_at_ms < first.effective_at_ms
            || exit.last_fill.available_at_ms < exit.last_fill.effective_at_ms
            || exit.reconciled_at_ms < exit.last_fill.available_at_ms.max(first.available_at_ms)
            || exit.outcome_available_at_ms < exit.reconciled_at_ms
        {
            return Err(Error::InvalidValidationTiming);
        }
        if exit.outcome_available_at_ms >= self.window.end_exclusive_ms {
            return Ok(FoldOutcomeDecision::ExcludedCrossesBoundary);
        }
        if exit.remaining_quantity != Decimal::ZERO {
            return Ok(FoldOutcomeDecision::ExcludedUnresolved);
        }
        Ok(FoldOutcomeDecision::IncludedTimingOnly)
    }
}
