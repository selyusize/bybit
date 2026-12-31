use super::Query;
use crate::{
    Error,
    simulation::{entity::dataset::DatasetManifest, port::dataset::Store},
};

pub(crate) struct Fetcher<S> {
    store: S,
}
impl<S: Store> Fetcher<S> {
    pub(crate) fn new(store: S) -> Self {
        Self { store }
    }

    pub(crate) fn fetch(&self, query: Query<'_>) -> Result<DatasetManifest, Error> {
        query.reference.validate()?;
        self.store.verify(query.reference)
    }
}
