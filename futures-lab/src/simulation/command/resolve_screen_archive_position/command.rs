use crate::simulation::entity::screen::ArchivePositionState;

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut ArchivePositionState<'b>,
    pub as_of_ms: u64,
}
