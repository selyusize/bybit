use super::Command;
use crate::{Error, simulation::entity::screen::FoldCandidateObservation};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_, '_>,
    ) -> Result<FoldCandidateObservation, Error> {
        command
            .state
            .observe(command.expected_start_ms, command.costs)
    }
}
