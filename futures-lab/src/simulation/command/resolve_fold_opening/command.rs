use crate::simulation::entity::screen::FoldOpeningState;

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut FoldOpeningState<'b>,
    pub as_of_ms: u64,
}
