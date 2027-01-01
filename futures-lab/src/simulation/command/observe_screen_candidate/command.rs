use crate::simulation::entity::screen::{CandidateState, ScreenCandidateInput};

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut CandidateState,
    pub input: ScreenCandidateInput<'b>,
}
