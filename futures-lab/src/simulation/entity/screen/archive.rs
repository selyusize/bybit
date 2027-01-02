use super::{
    ScreenArchiveExitScenario, ScreenArchiveFinancialScenario, ScreenCandidateInput,
    ScreenCandidateReport, ScreenCosts, ScreenEntryInput, ScreenEntryOutcome,
    ScreenEntryPriceModel, ScreenEntryReport, ScreenEntryScenario, ScreenLatency,
    candidate::CandidateState, entry::EntryResolution, screen::receipt,
};
use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind, CandleValues},
        dataset::{
            DatasetAvailability, DatasetClass, DatasetPartition, DatasetRange, DatasetRecord,
            DatasetRecordKind, DatasetRef, VerifiedDataset,
        },
        trend::TrendExposure,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const HOUR_MS: u64 = 3_600_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveClock {
    pub scenario_id: String,
    pub registered_at_ms: u64,
    pub archive_as_of_ms: u64,
    pub contract_delay_ms: u64,
    pub mark_delay_ms: u64,
    pub decision_delay_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveMinuteClock {
    pub scenario_id: String,
    pub registered_at_ms: u64,
    pub mark_delay_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveFundingClock {
    pub scenario_id: String,
    pub registered_at_ms: u64,
    pub rate_delay_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenArchiveRequest {
    pub symbol: String,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub latency: ScreenLatency,
    pub clock: ScreenArchiveClock,
    pub run_as_of_ms: u64,
}

#[derive(Clone, Copy)]
pub struct ScreenArchiveInput<'a> {
    pub expected_start_ms: u64,
    pub costs: Option<&'a ScreenCosts>,
    pub exposure: TrendExposure,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveHeader {
    pub model_version: &'static str,
    pub dataset: DatasetRef,
    pub data_sha256: String,
    pub source_availability: DatasetAvailability,
    pub request: ScreenArchiveRequest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_scenario: Option<ScreenEntryScenario>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minute_clock: Option<ScreenArchiveMinuteClock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub funding_clock: Option<ScreenArchiveFundingClock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_scenario: Option<ScreenArchiveExitScenario>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub financial_scenario: Option<ScreenArchiveFinancialScenario>,
    pub confirmation_eligible: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenArchiveUnknown {
    MissingFromSnapshot,
    ModeledUnavailable,
    Excluded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveSource {
    pub record: DatasetRecord,
    pub modeled_available_at_ms: u64,
    pub equivalent_records: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveReport {
    pub model_version: &'static str,
    pub source_availability: DatasetAvailability,
    pub clock: ScreenArchiveClock,
    pub contract_source: Option<ScreenArchiveSource>,
    pub contract_unknown: Option<ScreenArchiveUnknown>,
    pub mark_source: Option<ScreenArchiveSource>,
    pub mark_unknown: Option<ScreenArchiveUnknown>,
    pub row: ScreenCandidateReport,
    pub confirmation_eligible: bool,
}

pub(super) struct Projection {
    pub(super) candle: Option<Candle>,
    pub(super) source: Option<ScreenArchiveSource>,
    pub(super) unknown: Option<ScreenArchiveUnknown>,
}

pub(super) struct RateProjection {
    pub(super) rate: Option<Decimal>,
    pub(super) source: Option<ScreenArchiveSource>,
    pub(super) unknown: Option<ScreenArchiveUnknown>,
}

pub(crate) struct ArchiveState<'a> {
    header: ScreenArchiveHeader,
    exclusions: &'a [DatasetRange],
    contract: BTreeMap<u64, Vec<&'a DatasetRecord>>,
    mark: BTreeMap<u64, Vec<&'a DatasetRecord>>,
    minute_mark: BTreeMap<u64, Vec<&'a DatasetRecord>>,
    settled: BTreeMap<u64, Vec<&'a DatasetRecord>>,
    candidate: CandidateState,
    next_start_ms: u64,
}

pub(super) fn unknown(reason: ScreenArchiveUnknown) -> Projection {
    Projection {
        candle: None,
        source: None,
        unknown: Some(reason),
    }
}

fn decimal(payload: &Value, key: &str) -> Result<Decimal, Error> {
    let value = payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or(Error::InvalidScreen)?;
    Decimal::from_str_exact(value).map_err(|_| Error::InvalidScreen)
}

fn optional_decimal(payload: &Value, key: &str) -> Result<Option<Decimal>, Error> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => decimal(payload, key).map(Some),
    }
}

fn values(record: &DatasetRecord, kind: CandleKind) -> Result<CandleValues, Error> {
    let p = &record.payload;
    let v = CandleValues {
        open: decimal(p, "open")?,
        high: decimal(p, "high")?,
        low: decimal(p, "low")?,
        close: decimal(p, "close")?,
        volume_base: optional_decimal(p, "volume_base")?,
        turnover_quote: optional_decimal(p, "turnover_quote")?,
    };
    if !v.valid(kind) {
        return Err(Error::InvalidScreen);
    }
    Ok(v)
}

fn key(record: &DatasetRecord) -> (u64, &str, u64, &str) {
    (
        record.available_at_ms,
        &record.source_ref,
        record.sequence,
        &record.source_sha256,
    )
}

pub(super) fn project(
    records: Option<&[&DatasetRecord]>,
    kind: CandleKind,
    modeled_available_at_ms: u64,
    decision_at_ms: u64,
) -> Result<Projection, Error> {
    if modeled_available_at_ms > decision_at_ms {
        return Ok(unknown(ScreenArchiveUnknown::ModeledUnavailable));
    }
    let Some(records) = records else {
        return Ok(unknown(ScreenArchiveUnknown::MissingFromSnapshot));
    };
    let selected = records
        .iter()
        .copied()
        .min_by(|a, b| key(a).cmp(&key(b)))
        .ok_or(Error::InvalidScreen)?;
    let v = values(selected, kind)?;
    for record in records {
        if values(record, kind)? != v {
            return Err(Error::InvalidScreen);
        }
    }
    Ok(Projection {
        candle: Some(Candle {
            start_ms: selected.start_ms,
            effective_at_ms: selected.effective_at_ms,
            available_at_ms: modeled_available_at_ms,
            values: v,
            receipt: format!(
                "screen-assumed:{}:{}:{}",
                selected.source_ref, selected.sequence, selected.source_sha256
            ),
        }),
        source: Some(ScreenArchiveSource {
            record: selected.clone(),
            modeled_available_at_ms,
            equivalent_records: records.len(),
        }),
        unknown: None,
    })
}

impl<'a> ArchiveState<'a> {
    pub(crate) fn new(
        dataset: &'a VerifiedDataset,
        request: ScreenArchiveRequest,
    ) -> Result<Self, Error> {
        let manifest = dataset.manifest();
        let spec = &manifest.spec;
        let clock = &request.clock;
        if dataset.reference().partition == DatasetPartition::SealedControl
            || spec.partition == DatasetPartition::SealedControl
            || spec.data_class != DatasetClass::PublicHistorical
            || spec.availability_model != DatasetAvailability::RestReceipt
            || request.start_ms == 0
            || !request.start_ms.is_multiple_of(HOUR_MS)
            || !request.end_exclusive_ms.is_multiple_of(HOUR_MS)
            || request.start_ms >= request.end_exclusive_ms
            || request.start_ms < spec.start_ms
            || request.end_exclusive_ms > spec.end_exclusive_ms
            || !receipt(&clock.scenario_id)
            || clock.registered_at_ms == 0
            || clock.registered_at_ms > request.run_as_of_ms
            || clock.archive_as_of_ms < request.end_exclusive_ms
            || clock.archive_as_of_ms > request.run_as_of_ms
            || request
                .end_exclusive_ms
                .checked_add(clock.decision_delay_ms)
                .is_none_or(|last_decision| last_decision > request.run_as_of_ms)
            || clock.contract_delay_ms > HOUR_MS
            || clock.mark_delay_ms > HOUR_MS
            || clock.decision_delay_ms > HOUR_MS
        {
            return Err(Error::InvalidScreen);
        }
        let candidate = CandidateState::new(
            &request.symbol,
            DatasetAvailability::RestReceipt,
            request.start_ms,
            request.latency,
        )?;
        let mut contract: BTreeMap<u64, Vec<&DatasetRecord>> = BTreeMap::new();
        let mut mark: BTreeMap<u64, Vec<&DatasetRecord>> = BTreeMap::new();
        for r in dataset.records() {
            if r.symbol != request.symbol
                || r.start_ms < request.start_ms
                || r.start_ms >= request.end_exclusive_ms
                || r.start_ms.checked_add(HOUR_MS) != Some(r.effective_at_ms)
                || r.available_at_ms > clock.archive_as_of_ms
            {
                continue;
            }
            match r.kind {
                DatasetRecordKind::ContractCandle => {
                    contract.entry(r.start_ms).or_default().push(r)
                }
                DatasetRecordKind::MarkCandle => mark.entry(r.start_ms).or_default().push(r),
                _ => {}
            }
        }
        let next_start_ms = request.start_ms;
        Ok(Self {
            header: ScreenArchiveHeader {
                model_version: "F1-screen-archive-assumed-v1",
                dataset: dataset.reference().clone(),
                data_sha256: manifest.data_sha256.clone(),
                source_availability: DatasetAvailability::RestReceipt,
                request,
                entry_scenario: None,
                minute_clock: None,
                funding_clock: None,
                exit_scenario: None,
                financial_scenario: None,
                confirmation_eligible: false,
            },
            exclusions: &spec.exclusions,
            contract,
            mark,
            minute_mark: BTreeMap::new(),
            settled: BTreeMap::new(),
            candidate,
            next_start_ms,
        })
    }

    pub(super) fn seed_warmup(&mut self, warmup: &super::FoldWarmup) -> Result<(), Error> {
        let request = &self.header.request;
        if self.next_start_ms != request.start_ms
            || warmup.fold_start_ms != request.start_ms
            || warmup.request.symbol != request.symbol
            || warmup.request.clock != request.clock
            || warmup.request.run_as_of_ms != request.run_as_of_ms
        {
            return Err(Error::InvalidScreen);
        }
        let first = warmup.bars.first().ok_or(Error::InvalidScreen)?.start_ms;
        if warmup
            .bars
            .last()
            .ok_or(Error::InvalidScreen)?
            .end_exclusive_ms
            != request.start_ms
        {
            return Err(Error::InvalidScreen);
        }
        let mut candidate = CandidateState::new(
            &request.symbol,
            DatasetAvailability::RestReceipt,
            first,
            request.latency,
        )?;
        for bar in &warmup.bars {
            let row = candidate.observe(ScreenCandidateInput {
                expected_start_ms: bar.start_ms,
                decision_at_ms: bar.model_as_of_ms,
                contract: bar.contract.as_ref().map(|e| &e.candle),
                mark: bar.mark.as_ref().map(|e| &e.candle),
                costs: None,
                exposure: TrendExposure::Unknown,
            })?;
            if row.candidate.is_some() || row.trend.is_some_and(|t| t.candidate.is_some()) {
                return Err(Error::InvalidScreen);
            }
        }
        self.candidate = candidate;
        Ok(())
    }

    pub(crate) fn header(&self) -> &ScreenArchiveHeader {
        &self.header
    }

    pub(super) fn register_entry_scenario(&mut self, scenario: ScreenEntryScenario) {
        self.header.entry_scenario = Some(scenario);
    }

    pub(super) fn register_exit_scenario(
        &mut self,
        scenario: ScreenArchiveExitScenario,
    ) -> Result<(), Error> {
        if !receipt(&scenario.source_ref)
            || scenario.registered_at_ms == 0
            || scenario.registered_at_ms > self.header.request.run_as_of_ms
        {
            return Err(Error::InvalidScreen);
        }
        self.header.exit_scenario = Some(scenario);
        Ok(())
    }

    pub(super) fn register_financial_scenario(
        &mut self,
        scenario: ScreenArchiveFinancialScenario,
    ) -> Result<(), Error> {
        if self.header.exit_scenario.is_none()
            || self.header.funding_clock.is_none()
            || !receipt(&scenario.source_ref)
            || scenario.registered_at_ms == 0
            || scenario.registered_at_ms > self.header.request.run_as_of_ms
            || scenario.week_anchor_ms == 0
            || scenario.week_anchor_ms > self.header.request.start_ms
            || !scenario.week_anchor_ms.is_multiple_of(HOUR_MS)
        {
            return Err(Error::InvalidScreen);
        }
        self.header.financial_scenario = Some(scenario);
        Ok(())
    }

    pub(super) fn register_minute_clock(
        &mut self,
        dataset: &'a VerifiedDataset,
        clock: ScreenArchiveMinuteClock,
    ) -> Result<(), Error> {
        let request = &self.header.request;
        if !receipt(&clock.scenario_id)
            || clock.registered_at_ms == 0
            || clock.registered_at_ms > request.run_as_of_ms
            || clock.mark_delay_ms > 60_000
            || clock.mark_delay_ms > request.clock.decision_delay_ms
        {
            return Err(Error::InvalidScreen);
        }
        for r in dataset.records() {
            if r.symbol == request.symbol
                && r.kind == DatasetRecordKind::MarkCandle
                && r.start_ms >= request.start_ms
                && r.start_ms < request.end_exclusive_ms
                && r.start_ms.checked_add(60_000) == Some(r.effective_at_ms)
                && r.available_at_ms <= request.clock.archive_as_of_ms
            {
                self.minute_mark.entry(r.start_ms).or_default().push(r);
            }
        }
        self.header.minute_clock = Some(clock);
        Ok(())
    }

    pub(super) fn register_funding_clock(
        &mut self,
        dataset: &'a VerifiedDataset,
        clock: ScreenArchiveFundingClock,
    ) -> Result<(), Error> {
        let request = &self.header.request;
        if !receipt(&clock.scenario_id)
            || clock.registered_at_ms == 0
            || clock.registered_at_ms > request.run_as_of_ms
            || clock.rate_delay_ms > HOUR_MS
        {
            return Err(Error::InvalidScreen);
        }
        for r in dataset.records() {
            if r.symbol == request.symbol
                && r.kind == DatasetRecordKind::SettledFunding
                && r.start_ms >= request.start_ms
                && r.start_ms < request.end_exclusive_ms
                && r.available_at_ms <= request.clock.archive_as_of_ms
            {
                self.settled.entry(r.start_ms).or_default().push(r);
            }
        }
        self.header.funding_clock = Some(clock);
        Ok(())
    }

    pub(super) fn settled_times(&self, from: u64, until_exclusive: u64) -> Vec<u64> {
        self.settled
            .range(from..until_exclusive)
            .map(|(&at, _)| at)
            .collect()
    }

    pub(super) fn funding_rate(
        &self,
        settlement_ms: u64,
        as_of_ms: u64,
    ) -> Result<RateProjection, Error> {
        let clock = self
            .header
            .funding_clock
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let modeled = settlement_ms
            .checked_add(clock.rate_delay_ms)
            .ok_or(Error::Arithmetic)?;
        let missing = if modeled > as_of_ms {
            Some(ScreenArchiveUnknown::ModeledUnavailable)
        } else if self
            .exclusions
            .iter()
            .any(|r| r.start_ms <= settlement_ms && settlement_ms < r.end_exclusive_ms)
        {
            Some(ScreenArchiveUnknown::Excluded)
        } else if !self.settled.contains_key(&settlement_ms) {
            Some(ScreenArchiveUnknown::MissingFromSnapshot)
        } else {
            None
        };
        if let Some(reason) = missing {
            return Ok(RateProjection {
                rate: None,
                source: None,
                unknown: Some(reason),
            });
        }
        let records = self
            .settled
            .get(&settlement_ms)
            .ok_or(Error::InvalidScreen)?;
        let selected = records
            .iter()
            .copied()
            .min_by(|a, b| key(a).cmp(&key(b)))
            .ok_or(Error::InvalidScreen)?;
        let rate = decimal(&selected.payload, "settled_rate")?;
        if rate <= -Decimal::ONE || rate >= Decimal::ONE {
            return Err(Error::InvalidScreen);
        }
        for record in records {
            if decimal(&record.payload, "settled_rate")? != rate {
                return Err(Error::InvalidScreen);
            }
        }
        Ok(RateProjection {
            rate: Some(rate),
            source: Some(ScreenArchiveSource {
                record: selected.clone(),
                modeled_available_at_ms: modeled,
                equivalent_records: records.len(),
            }),
            unknown: None,
        })
    }

    pub(super) fn holding_reference(&self, deadline_ms: u64) -> Result<Projection, Error> {
        let end = deadline_ms / HOUR_MS * HOUR_MS;
        let start = end.checked_sub(HOUR_MS).ok_or(Error::Arithmetic)?;
        if deadline_ms - end >= 2_000
            || start < self.header.request.start_ms
            || end > self.header.request.end_exclusive_ms
        {
            return Ok(unknown(ScreenArchiveUnknown::MissingFromSnapshot));
        }
        if self
            .exclusions
            .iter()
            .any(|r| start < r.end_exclusive_ms && r.start_ms < end)
        {
            return Ok(unknown(ScreenArchiveUnknown::Excluded));
        }
        project(
            self.contract.get(&start).map(Vec::as_slice),
            CandleKind::Contract,
            end.checked_add(self.header.request.clock.contract_delay_ms)
                .ok_or(Error::Arithmetic)?,
            deadline_ms,
        )
    }

    pub(super) fn funding_mark_projection(
        &self,
        start: u64,
        interval: CandleInterval,
        decision: u64,
    ) -> Result<Projection, Error> {
        let end = start
            .checked_add(interval.milliseconds())
            .ok_or(Error::Arithmetic)?;
        if start < self.header.request.start_ms || end > self.header.request.end_exclusive_ms {
            return Ok(unknown(ScreenArchiveUnknown::MissingFromSnapshot));
        }
        let (index, delay) = match interval {
            CandleInterval::Hour => (&self.mark, self.header.request.clock.mark_delay_ms),
            CandleInterval::Minute => (
                &self.minute_mark,
                self.header
                    .minute_clock
                    .as_ref()
                    .ok_or(Error::InvalidScreen)?
                    .mark_delay_ms,
            ),
        };
        if self
            .exclusions
            .iter()
            .any(|r| start < r.end_exclusive_ms && r.start_ms < end)
        {
            return Ok(unknown(ScreenArchiveUnknown::Excluded));
        }
        project(
            index.get(&start).map(Vec::as_slice),
            CandleKind::Mark,
            end.checked_add(delay).ok_or(Error::Arithmetic)?,
            decision,
        )
    }

    pub(super) fn minute_projection(
        &self,
        start: u64,
        batch_decision_at_ms: u64,
    ) -> Result<(u64, Projection), Error> {
        let clock = self
            .header
            .minute_clock
            .as_ref()
            .ok_or(Error::InvalidScreen)?;
        let end = start.checked_add(60_000).ok_or(Error::Arithmetic)?;
        let as_of_ms = end
            .checked_add(clock.mark_delay_ms)
            .ok_or(Error::Arithmetic)?;
        if as_of_ms > batch_decision_at_ms
            || !start.is_multiple_of(60_000)
            || start < self.header.request.start_ms
            || end > self.header.request.end_exclusive_ms
        {
            return Err(Error::InvalidScreen);
        }
        let projection = if self
            .exclusions
            .iter()
            .any(|range| start < range.end_exclusive_ms && range.start_ms < end)
        {
            unknown(ScreenArchiveUnknown::Excluded)
        } else {
            project(
                self.minute_mark.get(&start).map(Vec::as_slice),
                CandleKind::Mark,
                as_of_ms,
                as_of_ms,
            )?
        };
        Ok((as_of_ms, projection))
    }

    pub(crate) fn observe(
        &mut self,
        input: ScreenArchiveInput<'_>,
    ) -> Result<ScreenArchiveReport, Error> {
        let start = input.expected_start_ms;
        if start != self.next_start_ms || start >= self.header.request.end_exclusive_ms {
            return Err(Error::InvalidScreen);
        }
        let end = start.checked_add(HOUR_MS).ok_or(Error::Arithmetic)?;
        let clock = &self.header.request.clock;
        let decision_at_ms = end
            .checked_add(clock.decision_delay_ms)
            .ok_or(Error::Arithmetic)?;
        let excluded = self
            .exclusions
            .iter()
            .any(|range| start < range.end_exclusive_ms && range.start_ms < end);
        let (contract, mark) = if excluded {
            (
                unknown(ScreenArchiveUnknown::Excluded),
                unknown(ScreenArchiveUnknown::Excluded),
            )
        } else {
            (
                project(
                    self.contract.get(&start).map(Vec::as_slice),
                    CandleKind::Contract,
                    end.checked_add(clock.contract_delay_ms)
                        .ok_or(Error::Arithmetic)?,
                    decision_at_ms,
                )?,
                project(
                    self.mark.get(&start).map(Vec::as_slice),
                    CandleKind::Mark,
                    end.checked_add(clock.mark_delay_ms)
                        .ok_or(Error::Arithmetic)?,
                    decision_at_ms,
                )?,
            )
        };
        let mut row = self.candidate.observe(ScreenCandidateInput {
            expected_start_ms: start,
            decision_at_ms,
            contract: contract.candle.as_ref(),
            mark: mark.candle.as_ref(),
            costs: input.costs,
            exposure: input.exposure,
        })?;
        row.model_version = "F1-screen-candidate-assumed-v1";
        if let Some(trend) = &mut row.trend {
            trend.model_version = "F1-001-trend-screen-assumed-v1";
        }
        self.next_start_ms = end;
        Ok(ScreenArchiveReport {
            model_version: "F1-screen-archive-assumed-v1",
            source_availability: DatasetAvailability::RestReceipt,
            clock: clock.clone(),
            contract_source: contract.source,
            contract_unknown: contract.unknown,
            mark_source: mark.source,
            mark_unknown: mark.unknown,
            row,
            confirmation_eligible: false,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ScreenArchiveEntryReport {
    pub model_version: &'static str,
    pub archive_candidate: ScreenArchiveReport,
    pub entry: ScreenEntryReport,
    pub confirmation_eligible: bool,
}

pub(crate) struct ArchiveEntryState<'a> {
    archive: ArchiveState<'a>,
    resolution: EntryResolution,
    pending: Option<ScreenArchiveReport>,
}

impl<'a> ArchiveEntryState<'a> {
    pub(crate) fn new(
        dataset: &'a VerifiedDataset,
        request: ScreenArchiveRequest,
        scenario: ScreenEntryScenario,
    ) -> Result<Self, Error> {
        if scenario.price_model != ScreenEntryPriceModel::ReferenceProxy {
            return Err(Error::InvalidScreen);
        }
        let resolution = EntryResolution::new(scenario.clone(), request.run_as_of_ms)?;
        let mut archive = ArchiveState::new(dataset, request)?;
        archive.register_entry_scenario(scenario);
        Ok(Self {
            archive,
            resolution,
            pending: None,
        })
    }

    pub(crate) fn header(&self) -> &ScreenArchiveHeader {
        self.archive.header()
    }

    pub(crate) fn observe(
        &mut self,
        input: ScreenArchiveInput<'_>,
    ) -> Result<ScreenArchiveReport, Error> {
        if self.pending.is_some() {
            return Err(Error::InvalidScreen);
        }
        let report = self.archive.observe(input)?;
        self.resolution.accept(&report.row)?;
        if report.row.candidate.is_some() {
            self.pending = Some(report.clone());
        }
        Ok(report)
    }

    pub(crate) fn resolve(&mut self, as_of_ms: u64) -> Result<ScreenArchiveEntryReport, Error> {
        if as_of_ms > self.archive.header.request.run_as_of_ms {
            return Err(Error::InvalidScreen);
        }
        let archive_candidate = self.pending.as_ref().ok_or(Error::InvalidScreen)?.clone();
        let entry = self.resolution.resolve(ScreenEntryInput {
            as_of_ms,
            price: None,
        })?;
        if entry.outcome != ScreenEntryOutcome::Pending {
            self.pending = None;
        }
        Ok(ScreenArchiveEntryReport {
            model_version: "F1-screen-archive-entry-assumed-v1",
            archive_candidate,
            entry,
            confirmation_eligible: false,
        })
    }
}
