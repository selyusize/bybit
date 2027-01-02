use super::Command;
use crate::{Error, simulation::entity::screen::FoldOpeningResolution};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<FoldOpeningResolution, Error> {
        command.state.resolve(command.as_of_ms)
    }
}
