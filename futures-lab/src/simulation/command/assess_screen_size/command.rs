use crate::simulation::entity::screen::ScreenSizingRequest;

pub(crate) struct Command<'a> {
    pub input: ScreenSizingRequest<'a>,
}
