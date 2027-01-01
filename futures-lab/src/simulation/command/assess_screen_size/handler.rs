use super::Command;
use crate::{
    Error,
    simulation::entity::screen::{ScreenSizingReport, evaluate_size},
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<ScreenSizingReport, Error> {
        evaluate_size(command.input)
    }
}
