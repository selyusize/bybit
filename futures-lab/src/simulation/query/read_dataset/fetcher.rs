use super::Query;
use crate::{
    Error,
    simulation::{
        entity::dataset::{DatasetPartition, VerifiedDataset},
        port::dataset::Store,
    },
};

pub(crate) struct Fetcher<S> {
    store: S,
}
impl<S: Store> Fetcher<S> {
    pub(crate) fn new(store: S) -> Self {
        Self { store }
    }

    pub(crate) fn fetch(&self, query: Query<'_>) -> Result<VerifiedDataset, Error> {
        query.reference.validate()?;
        if query.reference.partition == DatasetPartition::SealedControl {
            return Err(Error::DatasetSealed);
        }
        self.store.read(query.reference)
    }
}
