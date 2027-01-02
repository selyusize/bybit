use crate::simulation::entity::screen::{FoldCandidateState, ScreenCosts};

pub(crate) struct Command<'a, 'b, 'c> {
    pub state: &'a mut FoldCandidateState<'b>,
    pub expected_start_ms: u64,
    pub costs: Option<&'c ScreenCosts>,
}
