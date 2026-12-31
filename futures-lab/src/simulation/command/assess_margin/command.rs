use crate::simulation::entity::margin::MarginRequest;

pub(crate) struct Command<'a> {
    pub request: MarginRequest<'a>,
}
