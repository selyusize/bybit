use crate::simulation::entity::dataset::DatasetSpec;

pub(crate) struct Command<I> {
    pub spec: DatasetSpec,
    pub records: I,
}
