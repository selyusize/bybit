use crate::simulation::entity::f1_size::F1SizingRequest;

pub(crate) struct Command<'a> {
    pub input: F1SizingRequest<'a>,
}
