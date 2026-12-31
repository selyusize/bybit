use super::Command;
use crate::{
    Error,
    simulation::{
        entity::dataset::{DatasetRecord, DatasetRef},
        port::dataset::Store,
    },
};

pub(crate) struct Handler<S> {
    store: S,
}
impl<S: Store> Handler<S> {
    pub(crate) fn new(store: S) -> Self {
        Self { store }
    }

    pub(crate) fn handle<I>(&self, command: Command<I>) -> Result<DatasetRef, Error>
    where
        I: IntoIterator<Item = Result<DatasetRecord, Error>>,
    {
        command.spec.validate()?;
        self.store.seal(command.spec, command.records)
    }
}
