use crate::simulation::entity::trend::{TrendInput, TrendState};

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut TrendState,
    pub input: TrendInput<'b>,
}
