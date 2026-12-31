use crate::simulation::entity::dataset::DatasetRef;

pub(crate) struct Query<'a> {
    pub reference: &'a DatasetRef,
}
