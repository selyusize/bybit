use super::Query;
use crate::{
    Error,
    simulation::{entity::screen_run::Scenario, port::screen_run::ScenarioSource},
};

pub(crate) struct Fetcher {
    source: Box<dyn ScenarioSource>,
}

impl Fetcher {
    pub(crate) fn new(source: Box<dyn ScenarioSource>) -> Self {
        Self { source }
    }

    pub(crate) fn fetch(&self, query: Query) -> Result<Scenario, Error> {
        self.source.read(&query.path)
    }
}
