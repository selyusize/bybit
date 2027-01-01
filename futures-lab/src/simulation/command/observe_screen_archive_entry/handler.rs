use super::Command;
use crate::{Error, simulation::entity::screen::ScreenArchiveReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_, '_>,
    ) -> Result<ScreenArchiveReport, Error> {
        command.state.observe(command.input)
    }
}
