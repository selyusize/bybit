use crate::simulation::entity::screen::{ArchiveState, ScreenArchiveInput};

pub(crate) struct Command<'a, 'b, 'c> {
    pub state: &'a mut ArchiveState<'b>,
    pub input: ScreenArchiveInput<'c>,
}
