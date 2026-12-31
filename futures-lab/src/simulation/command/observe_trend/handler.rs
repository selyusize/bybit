use super::Command;
use crate::{Error, simulation::entity::trend::TrendReport};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_, '_>) -> Result<TrendReport, Error> {
        command.state.observe(command.input)
    }
}
