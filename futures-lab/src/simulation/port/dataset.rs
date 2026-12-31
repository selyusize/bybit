use crate::{
    Error,
    simulation::entity::dataset::{
        DatasetManifest, DatasetRecord, DatasetRef, DatasetSpec, VerifiedDataset,
    },
};

pub(crate) trait Store {
    fn seal<I>(&self, spec: DatasetSpec, records: I) -> Result<DatasetRef, Error>
    where
        I: IntoIterator<Item = Result<DatasetRecord, Error>>;
    fn verify(&self, reference: &DatasetRef) -> Result<DatasetManifest, Error>;
    fn read(&self, reference: &DatasetRef) -> Result<VerifiedDataset, Error>;
}
