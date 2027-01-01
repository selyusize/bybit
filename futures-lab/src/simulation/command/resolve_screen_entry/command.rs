use crate::simulation::entity::screen::{EntryState, ScreenEntryInput};

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut EntryState,
    pub input: ScreenEntryInput<'b>,
}
