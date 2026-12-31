use super::Command;
use crate::{
    Error,
    simulation::{
        entity::{
            dataset::{DatasetPartition, valid_sha256},
            replay::{
                ReplayCheckpoint, ReplayDecision, ReplayEntry, ReplayReport, ReplayRow, ReplayTie,
            },
        },
        port::replay::{Clock, Source},
    },
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub(crate) struct Handler<C, S> {
    clock: C,
    source: S,
}

impl<C: Clock, S: Source> Handler<C, S> {
    pub(crate) fn new(clock: C, source: S) -> Self {
        Self { clock, source }
    }

    pub(crate) fn handle(&self, command: Command<'_>) -> Result<ReplayReport, Error> {
        let as_of_ms = self.clock.now_ms();
        if as_of_ms == 0 {
            return Err(Error::ReplayClock);
        }
        let previous = command.checkpoint;
        if previous.is_some_and(|checkpoint| checkpoint.as_of_ms > as_of_ms) {
            return Err(Error::ReplayClock);
        }
        let mut input = self.source.read_until(as_of_ms)?;
        if input.reference.partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        if input
            .records
            .iter()
            .any(|record| record.available_at_ms > as_of_ms)
        {
            return Err(Error::ReplaySource);
        }
        input.records.sort_unstable_by(|a, b| {
            (a.available_at_ms, &a.source_ref, a.sequence).cmp(&(
                b.available_at_ms,
                &b.source_ref,
                b.sequence,
            ))
        });

        let skip = if let Some(checkpoint) = previous {
            if checkpoint.version != 1
                || &checkpoint.reference != input.reference
                || checkpoint.as_of_ms == 0
                || !valid_sha256(&checkpoint.journal_sha256)
            {
                return Err(Error::ReplayCheckpoint);
            }
            let consumed = input
                .records
                .partition_point(|record| record.available_at_ms <= checkpoint.as_of_ms);
            if u64::try_from(consumed).map_err(|_| Error::ReplaySource)? != checkpoint.consumed {
                return Err(Error::ReplayCheckpoint);
            }
            consumed
        } else {
            0
        };

        let mut chain = [0u8; 32];
        if skip == 0
            && previous.is_some_and(|checkpoint| checkpoint.journal_sha256 != hex::encode(chain))
        {
            return Err(Error::ReplayCheckpoint);
        }
        let mut entries = Vec::new();
        let mut watermark = HashMap::new();
        let mut index = 0;
        while index < input.records.len() {
            let at = input.records[index].available_at_ms;
            let end = index
                + input.records[index..].partition_point(|record| record.available_at_ms == at);
            let batch = &input.records[index..end];
            let tie = if batch.first().map(|record| &record.source_ref)
                != batch.last().map(|record| &record.source_ref)
            {
                ReplayTie::CrossSourceUnknown
            } else {
                ReplayTie::SingleSourceSequence
            };
            for (offset, record) in batch.iter().enumerate() {
                let key = (record.symbol.as_str(), record.kind);
                let late_effective = watermark
                    .get(&key)
                    .is_some_and(|&effective| record.effective_at_ms < effective);
                let decision = if tie == ReplayTie::CrossSourceUnknown {
                    ReplayDecision::AmbiguousOrderNoAction
                } else if record.effective_at_ms > at {
                    ReplayDecision::NotYetEffectiveNoAction
                } else if late_effective {
                    ReplayDecision::LateObservationNoRevision
                } else {
                    ReplayDecision::ObserveOnly
                };
                let position = index + offset + 1;
                let row = ReplayRow {
                    version: 1,
                    ordinal: u64::try_from(position).map_err(|_| Error::ReplaySource)?,
                    decision_at_ms: at,
                    partition: input.reference.partition,
                    data_class: input.data_class,
                    availability_model: input.availability_model,
                    coverage: input.coverage,
                    tie,
                    late_effective,
                    decision,
                    record: (*record).clone(),
                };
                let bytes = serde_json::to_vec(&row).map_err(|_| Error::ReplaySource)?;
                let mut digest = Sha256::new();
                digest.update(b"futures-lab/replay/v1\0");
                digest.update(chain);
                digest.update(bytes);
                chain = digest.finalize().into();
                let chain_sha256 = hex::encode(chain);
                if position == skip
                    && previous.is_some_and(|checkpoint| checkpoint.journal_sha256 != chain_sha256)
                {
                    return Err(Error::ReplayCheckpoint);
                }
                if position > skip {
                    entries.push(ReplayEntry { row, chain_sha256 });
                }
                if tie == ReplayTie::SingleSourceSequence && record.effective_at_ms <= at {
                    let maximum = watermark.entry(key).or_insert(record.effective_at_ms);
                    *maximum = (*maximum).max(record.effective_at_ms);
                }
            }
            if tie == ReplayTie::CrossSourceUnknown {
                for record in batch {
                    if record.effective_at_ms <= at {
                        let key = (record.symbol.as_str(), record.kind);
                        let maximum = watermark.entry(key).or_insert(record.effective_at_ms);
                        *maximum = (*maximum).max(record.effective_at_ms);
                    }
                }
            }
            index = end;
        }

        Ok(ReplayReport {
            entries,
            checkpoint: ReplayCheckpoint {
                version: 1,
                reference: input.reference.clone(),
                as_of_ms,
                consumed: u64::try_from(index).map_err(|_| Error::ReplaySource)?,
                journal_sha256: hex::encode(chain),
            },
            data_class: input.data_class,
            availability_model: input.availability_model,
            coverage: input.coverage,
            execution_ready: false,
        })
    }
}
