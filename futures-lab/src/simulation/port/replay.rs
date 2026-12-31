use crate::{
    Error,
    simulation::entity::dataset::{
        DatasetAvailability, DatasetClass, DatasetCoverage, DatasetRecord, DatasetRef,
    },
};

pub(crate) trait Clock {
    fn now_ms(&self) -> u64;
}

pub(crate) struct VisibleInput<'a> {
    pub reference: &'a DatasetRef,
    pub data_class: DatasetClass,
    pub availability_model: DatasetAvailability,
    pub coverage: DatasetCoverage,
    pub records: Vec<&'a DatasetRecord>,
}

pub(crate) trait Source {
    fn read_until(&self, as_of_ms: u64) -> Result<VisibleInput<'_>, Error>;
}
