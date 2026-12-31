use crate::{
    Error,
    simulation::{
        command::calculate_sizing::{Command, Handler, SizingReport},
        query::read_sizing_scenario::{Fetcher, Query},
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

    pub(crate) fn handle(&self, path: PathBuf) -> Result<SizingReport, Error> {
        let scenario = self.fetcher.fetch(Query { path })?;
        self.handler.handle(Command { scenario })
    }
}
