#[allow(clippy::module_inception)]
mod dataset;

pub(crate) use dataset::valid_sha256;
pub use dataset::{
    DatasetAvailability, DatasetClass, DatasetCoverage, DatasetManifest, DatasetPartition,
    DatasetRange, DatasetRecord, DatasetRecordKind, DatasetRef, DatasetSource, DatasetSpec,
    SegmentManifest, VerifiedDataset,
};
