use super::Command;
use crate::{Error, simulation::entity::screen::ScreenCandidateReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<ScreenCandidateReport, Error> {
        command.state.observe(command.input)
    }
}
