use super::{
    ScreenArchiveClock, ScreenArchiveUnknown,
    archive::{Projection, project, unknown},
    screen::receipt,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleKind},
        dataset::{
            DatasetAvailability, DatasetClass, DatasetRecord, DatasetRecordKind, DatasetRef,
            VerifiedDataset,
        },
        validation::SelectionFold,
    },
};
use serde::Serialize;
use std::collections::BTreeMap;

const HOUR_MS: u64 = 3_600_000;
const MIN_HOURS: u16 = 21;
const MAX_HOURS: u16 = 30 * 24 + MIN_HOURS;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FoldWarmupRequest {
    pub symbol: String,
    pub hours: u16,
    pub clock: ScreenArchiveClock,
    pub run_as_of_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct FoldWarmupEvidence {
    pub candle: Candle,
    pub original_available_at_ms: u64,
    pub source_ref: String,
    pub source_sha256: String,
    pub sequence: u64,
    pub equivalent_records: usize,
}

#[derive(Debug, Serialize)]
pub struct FoldWarmupBar {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub model_as_of_ms: u64,
    pub contract: Option<FoldWarmupEvidence>,
    pub contract_unknown: Option<ScreenArchiveUnknown>,
    pub mark: Option<FoldWarmupEvidence>,
    pub mark_unknown: Option<ScreenArchiveUnknown>,
}

#[derive(Debug, Serialize)]
pub struct FoldWarmup {
    pub model_version: &'static str,
    pub dataset: DatasetRef,
    pub data_sha256: String,
    pub source_availability: DatasetAvailability,
    pub request: FoldWarmupRequest,
    pub fold_start_ms: u64,
    pub bars: Vec<FoldWarmupBar>,
    pub confirmation_eligible: bool,
}

fn evidence(
    p: Projection,
) -> Result<(Option<FoldWarmupEvidence>, Option<ScreenArchiveUnknown>), Error> {
    match (p.candle, p.source, p.unknown) {
        (Some(candle), Some(source), None) => Ok((
            Some(FoldWarmupEvidence {
                candle,
                original_available_at_ms: source.record.available_at_ms,
                source_ref: source.record.source_ref,
                source_sha256: source.record.source_sha256,
                sequence: source.record.sequence,
                equivalent_records: source.equivalent_records,
            }),
            None,
        )),
        (None, None, Some(reason)) => Ok((None, Some(reason))),
        _ => Err(Error::InvalidScreen),
    }
}

pub(crate) fn warmup(
    fold: &SelectionFold,
    dataset: &VerifiedDataset,
    request: &FoldWarmupRequest,
) -> Result<FoldWarmup, Error> {
    fold.require_warmup_dataset(dataset.reference())?;
    let spec = &dataset.manifest().spec;
    let fold_start = fold.window().start_ms;
    let clock = &request.clock;
    if !(MIN_HOURS..=MAX_HOURS).contains(&request.hours)
        || !matches!(request.symbol.as_str(), "BTCUSDT" | "ETHUSDT")
        || spec.data_class != DatasetClass::PublicHistorical
        || spec.availability_model != DatasetAvailability::RestReceipt
        || !receipt(&clock.scenario_id)
        || clock.registered_at_ms == 0
        || clock.registered_at_ms > request.run_as_of_ms
        || clock.archive_as_of_ms < fold_start
        || clock.archive_as_of_ms > request.run_as_of_ms
        || clock.contract_delay_ms > HOUR_MS
        || clock.mark_delay_ms > HOUR_MS
        || clock.decision_delay_ms > HOUR_MS
    {
        return Err(Error::InvalidScreen);
    }
    let first = fold_start
        .checked_sub(u64::from(request.hours) * HOUR_MS)
        .ok_or(Error::InvalidValidationTiming)?;
    if first < dataset.reference().partition.bounds().0 {
        return Err(Error::ValidationFoldMismatch);
    }
    let mut contract: BTreeMap<u64, Vec<&DatasetRecord>> = BTreeMap::new();
    let mut mark: BTreeMap<u64, Vec<&DatasetRecord>> = BTreeMap::new();
    for r in dataset.records() {
        if r.symbol != request.symbol
            || r.start_ms < first
            || r.start_ms >= fold_start
            || r.start_ms.checked_add(HOUR_MS) != Some(r.effective_at_ms)
            || r.available_at_ms > clock.archive_as_of_ms
        {
            continue;
        }
        match r.kind {
            DatasetRecordKind::ContractCandle => contract.entry(r.start_ms).or_default().push(r),
            DatasetRecordKind::MarkCandle => mark.entry(r.start_ms).or_default().push(r),
            _ => {}
        }
    }
    let mut bars = Vec::with_capacity(usize::from(request.hours));
    for i in 0..u64::from(request.hours) {
        let start = first + i * HOUR_MS;
        let end = start + HOUR_MS;
        let decision = end
            .checked_add(clock.decision_delay_ms)
            .ok_or(Error::Arithmetic)?
            .min(fold_start);
        let excluded = spec
            .exclusions
            .iter()
            .any(|r| start < r.end_exclusive_ms && r.start_ms < end);
        let (c, m) = if excluded {
            (
                unknown(ScreenArchiveUnknown::Excluded),
                unknown(ScreenArchiveUnknown::Excluded),
            )
        } else {
            (
                project(
                    contract.get(&start).map(Vec::as_slice),
                    CandleKind::Contract,
                    end.checked_add(clock.contract_delay_ms)
                        .ok_or(Error::Arithmetic)?,
                    decision,
                )?,
                project(
                    mark.get(&start).map(Vec::as_slice),
                    CandleKind::Mark,
                    end.checked_add(clock.mark_delay_ms)
                        .ok_or(Error::Arithmetic)?,
                    decision,
                )?,
            )
        };
        let (contract, contract_unknown) = evidence(c)?;
        let (mark, mark_unknown) = evidence(m)?;
        bars.push(FoldWarmupBar {
            start_ms: start,
            end_exclusive_ms: end,
            model_as_of_ms: decision,
            contract,
            contract_unknown,
            mark,
            mark_unknown,
        });
    }
    Ok(FoldWarmup {
        model_version: "F1-fold-warmup-assumed-v1",
        dataset: dataset.reference().clone(),
        data_sha256: dataset.manifest().data_sha256.clone(),
        source_availability: spec.availability_model,
        request: request.clone(),
        fold_start_ms: fold_start,
        bars,
        confirmation_eligible: false,
    })
}
