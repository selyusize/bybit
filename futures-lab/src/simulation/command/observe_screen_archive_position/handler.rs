use super::Command;
use crate::{Error, ScreenArchivePositionObservation};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_, '_>,
    ) -> Result<ScreenArchivePositionObservation, Error> {
        command.state.observe(command.input)
    }
}
