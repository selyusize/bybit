use super::Command;
use crate::{Error, simulation::entity::screen::FoldReductionResolution};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_>,
    ) -> Result<FoldReductionResolution, Error> {
        command.state.resolve_reduction(command.as_of_ms)
    }
}
