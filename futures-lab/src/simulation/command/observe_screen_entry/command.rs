use crate::simulation::entity::screen::{EntryState, ScreenCandidateInput};

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut EntryState,
    pub input: ScreenCandidateInput<'b>,
}
