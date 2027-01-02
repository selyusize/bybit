use super::Command;
use crate::{Error, simulation::entity::screen::FoldOpeningObservation};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<FoldOpeningObservation, Error> {
        command.state.observe(command.expected_start_ms)
    }
}
