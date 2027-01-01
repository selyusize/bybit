use crate::simulation::entity::screen::ScreenBarRequest;

pub(crate) struct Command<'a> {
    pub input: ScreenBarRequest<'a>,
}
