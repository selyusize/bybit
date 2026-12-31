use crate::{
    Error,
    simulation::{
        entity::dataset::VerifiedDataset,
        port::replay::{Clock, Source, VisibleInput},
    },
};

pub(crate) struct ControlledClock<F>(pub F);

impl<F: Fn() -> u64> Clock for ControlledClock<F> {
    fn now_ms(&self) -> u64 {
        (self.0)()
    }
}

pub(crate) struct DatasetSource<'a>(pub &'a VerifiedDataset);

impl Source for DatasetSource<'_> {
    fn read_until(&self, as_of_ms: u64) -> Result<VisibleInput<'_>, Error> {
        let dataset = self.0;
        Ok(VisibleInput {
            reference: dataset.reference(),
            data_class: dataset.manifest().spec.data_class,
            availability_model: dataset.manifest().spec.availability_model,
            coverage: dataset.manifest().coverage,
            records: dataset
                .records()
                .iter()
                .filter(|record| record.available_at_ms <= as_of_ms)
                .collect(),
        })
    }
}
