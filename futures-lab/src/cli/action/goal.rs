use crate::{
    Error,
    simulation::{
        command::calculate_goal::{Command, Handler, Report},
        query::read_goal_scenario::{Fetcher, Query},
    },
};
use std::path::PathBuf;

pub(crate) struct Action {
    fetcher: Fetcher,
    handler: Handler,
}

impl Action {
    pub(crate) fn new(fetcher: Fetcher, handler: Handler) -> Self {
        Self { fetcher, handler }
    }

    pub(crate) fn handle(&self, path: PathBuf) -> Result<Report, Error> {
        let scenario = self.fetcher.fetch(Query { path })?;
        self.handler.handle(Command { scenario })
    }
}
