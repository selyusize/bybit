use super::Query;
use crate::{
    Error,
    simulation::{entity::sizing_scenario::Scenario, port::sizing_scenario_source::Source},
};

pub(crate) struct Fetcher {
    source: Box<dyn Source>,
}

impl Fetcher {
    pub(crate) fn new(source: Box<dyn Source>) -> Self {
        Self { source }
    }

    pub(crate) fn fetch(&self, query: Query) -> Result<Scenario, Error> {
        self.source.read(&query.path)
    }
}
