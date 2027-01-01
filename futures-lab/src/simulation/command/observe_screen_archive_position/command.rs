use crate::simulation::entity::screen::{ArchivePositionState, ScreenArchivePositionInput};

pub(crate) struct Command<'a, 'b, 'c> {
    pub state: &'a mut ArchivePositionState<'b>,
    pub input: ScreenArchivePositionInput<'c>,
}
