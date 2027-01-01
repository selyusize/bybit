use crate::simulation::entity::screen::{ArchiveEntryState, ScreenArchiveInput};

pub(crate) struct Command<'a, 'b, 'c> {
    pub state: &'a mut ArchiveEntryState<'b>,
    pub input: ScreenArchiveInput<'c>,
}
