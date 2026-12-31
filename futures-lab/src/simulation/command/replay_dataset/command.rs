use crate::simulation::entity::replay::ReplayCheckpoint;

pub(crate) struct Command<'a> {
    pub checkpoint: Option<&'a ReplayCheckpoint>,
}
