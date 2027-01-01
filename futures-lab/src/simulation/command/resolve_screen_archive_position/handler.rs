use super::Command;
use crate::{Error, ScreenArchivePositionResolution};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(
        &self,
        command: Command<'_, '_>,
    ) -> Result<ScreenArchivePositionResolution, Error> {
        command.state.resolve(command.as_of_ms)
    }
}
