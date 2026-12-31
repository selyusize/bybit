use crate::{
    Error,
    simulation::{entity::sizing_scenario::Scenario, port::sizing_scenario_source::Source},
};
use std::{fs::File, io::Read, path::Path};

pub(crate) struct FileSource;

impl Source for FileSource {
    fn read(&self, path: &Path) -> Result<Scenario, Error> {
        let file = File::open(path).map_err(|_| Error::ReadScenario)?;
        let mut content = Vec::new();
        file.take(16_385)
            .read_to_end(&mut content)
            .map_err(|_| Error::ReadScenario)?;
        if content.len() > 16_384 {
            return Err(Error::InvalidSizingScenario);
        }
        serde_json::from_slice(&content).map_err(|_| Error::InvalidSizingScenario)
    }
}
