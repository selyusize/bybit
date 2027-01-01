use super::Command;
use crate::{
    Error,
    simulation::entity::screen::{ScreenBarReport, evaluate},
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<ScreenBarReport, Error> {
        evaluate(command.input)
    }
}
