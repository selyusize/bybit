use crate::{
    Error,
    simulation::{entity::screen_run::Scenario, port::screen_run::ScenarioSource},
};
use std::{fs::File, io::Read, path::Path};

const LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) struct FileSource;

impl ScenarioSource for FileSource {
    fn read(&self, path: &Path) -> Result<Scenario, Error> {
        let file = File::open(path).map_err(|_| Error::ReadScenario)?;
        let mut content = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut content)
            .map_err(|_| Error::ReadScenario)?;
        if content.len() as u64 > LIMIT {
            return Err(Error::InvalidScreen);
        }
        serde_json::from_slice(&content).map_err(|_| Error::InvalidScreen)
    }
}
