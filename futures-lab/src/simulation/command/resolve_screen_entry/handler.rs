use super::Command;
use crate::{Error, simulation::entity::screen::ScreenEntryReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<ScreenEntryReport, Error> {
        command.state.resolve(command.input)
    }
}
