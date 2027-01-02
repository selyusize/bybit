use crate::simulation::entity::screen::FoldOpeningState;

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut FoldOpeningState<'b>,
    pub expected_start_ms: u64,
}
