use crate::{
    Error,
    simulation::{entity::goal_scenario::Scenario, port::goal_scenario_source::Source},
};
use std::{fs::File, io::Read, path::Path};

pub(crate) struct FileSource;

impl Source for FileSource {
    fn read(&self, path: &Path) -> Result<Scenario, Error> {
        let file = File::open(path).map_err(|_| Error::ReadScenario)?;
        let mut content = Vec::new();
        file.take(4097)
            .read_to_end(&mut content)
            .map_err(|_| Error::ReadScenario)?;
        if content.len() > 4096 {
            return Err(Error::InvalidScenario);
        }
        serde_json::from_slice(&content).map_err(|_| Error::InvalidScenario)
    }
}
