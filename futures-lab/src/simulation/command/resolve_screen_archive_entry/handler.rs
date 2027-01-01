use super::Command;
use crate::{Error, simulation::entity::screen::ScreenArchiveEntryReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_>,
    ) -> Result<ScreenArchiveEntryReport, Error> {
        command.state.resolve(command.as_of_ms)
    }
}
