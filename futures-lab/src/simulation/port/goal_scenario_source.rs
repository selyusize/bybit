use crate::{Error, simulation::entity::goal_scenario::Scenario};
use std::path::Path;

pub(crate) trait Source {
    fn read(&self, path: &Path) -> Result<Scenario, Error>;
}
