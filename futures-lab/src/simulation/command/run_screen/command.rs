use crate::simulation::entity::{dataset::VerifiedDataset, screen_run::Scenario};

pub(crate) struct Command<'a, J> {
    pub dataset: &'a VerifiedDataset,
    pub scenario: &'a Scenario,
    pub journal: J,
}
