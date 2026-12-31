use crate::simulation::entity::protection::{ProtectionEvent, ProtectionState};

pub(crate) struct Command<'a, 'b> {
    pub state: &'a mut ProtectionState,
    pub event: ProtectionEvent<'b>,
}
