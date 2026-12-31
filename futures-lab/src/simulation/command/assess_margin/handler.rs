use super::Command;
use crate::{
    Error,
    simulation::entity::margin::{MarginReport, evaluate},
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<MarginReport, Error> {
        evaluate(command.request)
    }
}
