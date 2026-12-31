use super::Command;
use crate::{Error, simulation::entity::protection::ProtectionReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<ProtectionReport, Error> {
        command.state.apply(command.event)
    }
}
