use crate::simulation::entity::screen::ArchiveEntryState;

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut ArchiveEntryState<'b>,
    pub as_of_ms: u64,
}
