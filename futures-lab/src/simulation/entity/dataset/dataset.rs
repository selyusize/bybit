use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetPartition {
    Preparation,
    Validation1,
    Validation2,
    SealedControl,
}

impl DatasetPartition {
    pub fn path_name(self) -> &'static str {
        match self {
            Self::Preparation => "preparation",
            Self::Validation1 => "validation_1",
            Self::Validation2 => "validation_2",
            Self::SealedControl => "sealed_control",
        }
    }

    pub fn bounds(self) -> (u64, u64) {
        match self {
            Self::Preparation => (1_734_307_200_000, 1_765_756_800_000),
            Self::Validation1 => (1_765_756_800_000, 1_773_619_200_000),
            Self::Validation2 => (1_773_619_200_000, 1_781_481_600_000),
            Self::SealedControl => (1_781_481_600_000, 1_797_206_400_000),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetClass {
    Fixture,
    PublicHistorical,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetAvailability {
    SyntheticFixture,
    RestReceipt,
    CapturedArrival,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetCoverage {
    FixtureOnly,
    Unassessed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetRange {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetSpec {
    pub partition: DatasetPartition,
    pub data_class: DatasetClass,
    pub availability_model: DatasetAvailability,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub exclusions: Vec<DatasetRange>,
}

impl DatasetSpec {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        let (start, end) = self.partition.bounds();
        if self.start_ms < start
            || self.end_exclusive_ms > end
            || self.start_ms >= self.end_exclusive_ms
            || self.exclusions.len() > 1024
            || (self.data_class == DatasetClass::Fixture)
                != (self.availability_model == DatasetAvailability::SyntheticFixture)
        {
            return Err(Error::InvalidDataset);
        }
        let mut previous = self.start_ms;
        for range in &self.exclusions {
            if range.start_ms < previous
                || range.end_exclusive_ms > self.end_exclusive_ms
                || range.start_ms >= range.end_exclusive_ms
            {
                return Err(Error::InvalidDataset);
            }
            previous = range.end_exclusive_ms;
        }
        Ok(())
    }

    pub(crate) fn coverage(&self) -> DatasetCoverage {
        match self.data_class {
            DatasetClass::Fixture => DatasetCoverage::FixtureOnly,
            DatasetClass::PublicHistorical => DatasetCoverage::Unassessed,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetRecordKind {
    ContractCandle,
    MarkCandle,
    SettledFunding,
    FundingEstimate,
    FeeTerms,
    RiskTerms,
    FundingIntervalTerms,
    MarketEvent,
    Quality,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetRecord {
    pub source_ref: String,
    pub source_sha256: String,
    pub sequence: u64,
    pub symbol: String,
    pub kind: DatasetRecordKind,
    pub start_ms: u64,
    pub effective_at_ms: u64,
    pub available_at_ms: u64,
    pub payload: Value,
}

impl DatasetRecord {
    pub(crate) fn validate(&self, spec: &DatasetSpec) -> Result<(), Error> {
        if self.sequence == 0
            || !matches!(self.symbol.as_str(), "BTCUSDT" | "ETHUSDT")
            || self.source_ref.is_empty()
            || self.source_ref.len() > 256
            || !self
                .source_ref
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
            || !valid_sha256(&self.source_sha256)
            || self.start_ms < spec.start_ms
            || self.start_ms >= spec.end_exclusive_ms
            || self.start_ms > self.effective_at_ms
            || self.effective_at_ms > spec.end_exclusive_ms
            || self.available_at_ms == 0
            || !self.payload.is_object()
        {
            return Err(Error::InvalidDataset);
        }
        let mut nodes = 0usize;
        if !valid_payload(&self.payload, 0, &mut nodes) {
            return Err(Error::InvalidDataset);
        }
        match self.kind {
            DatasetRecordKind::ContractCandle | DatasetRecordKind::MarkCandle => {
                let duration = self.effective_at_ms - self.start_ms;
                if !matches!(duration, 60_000 | 3_600_000)
                    || !self.start_ms.is_multiple_of(duration)
                    || self.available_at_ms < self.effective_at_ms
                {
                    return Err(Error::InvalidDataset);
                }
            }
            DatasetRecordKind::SettledFunding
                if self.start_ms != self.effective_at_ms
                    || self.available_at_ms < self.effective_at_ms =>
            {
                return Err(Error::InvalidDataset);
            }
            _ => {}
        }
        if spec.exclusions.iter().any(|r| {
            if self.start_ms == self.effective_at_ms {
                r.start_ms <= self.start_ms && self.start_ms < r.end_exclusive_ms
            } else {
                self.start_ms < r.end_exclusive_ms && r.start_ms < self.effective_at_ms
            }
        }) {
            return Err(Error::InvalidDataset);
        }
        Ok(())
    }
}

fn valid_payload(value: &Value, depth: usize, nodes: &mut usize) -> bool {
    *nodes += 1;
    if depth > 32 || *nodes > 16_384 {
        return false;
    }
    match value {
        Value::Array(values) => values.iter().all(|v| valid_payload(v, depth + 1, nodes)),
        Value::Object(values) => values
            .iter()
            .all(|(key, v)| key.len() <= 256 && valid_payload(v, depth + 1, nodes)),
        Value::String(value) => value.len() <= 256 * 1024,
        _ => true,
    }
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetRef {
    pub partition: DatasetPartition,
    pub manifest_sha256: String,
}

impl DatasetRef {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if !valid_sha256(&self.manifest_sha256) {
            return Err(Error::InvalidDataset);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetSource {
    pub source_ref: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SegmentManifest {
    pub file: String,
    pub first_ordinal: u64,
    pub last_ordinal: u64,
    pub rows: u64,
    pub uncompressed_bytes: u64,
    pub compressed_bytes: u64,
    pub uncompressed_sha256: String,
    pub compressed_sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetManifest {
    pub version: u8,
    pub experiment_id: String,
    pub spec: DatasetSpec,
    pub coverage: DatasetCoverage,
    pub record_count: u64,
    pub uncompressed_bytes: u64,
    pub data_sha256: String,
    pub sources: Vec<DatasetSource>,
    pub segments: Vec<SegmentManifest>,
}

#[derive(Debug, Serialize)]
pub struct VerifiedDataset {
    pub(crate) reference: DatasetRef,
    pub(crate) manifest: DatasetManifest,
    pub(crate) records: Vec<DatasetRecord>,
}

impl VerifiedDataset {
    pub fn reference(&self) -> &DatasetRef {
        &self.reference
    }
    pub fn manifest(&self) -> &DatasetManifest {
        &self.manifest
    }
    pub fn records(&self) -> &[DatasetRecord] {
        &self.records
    }
}
