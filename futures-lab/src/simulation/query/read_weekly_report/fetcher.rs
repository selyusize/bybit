use super::Query;
use crate::{Error, ScreenWeeklyReport, simulation::port::screen_run::ReportSource};

pub(crate) struct Fetcher<S> {
    source: S,
}

impl<S: ReportSource> Fetcher<S> {
    pub(crate) fn new(source: S) -> Self {
        Self { source }
    }

    pub(crate) fn fetch(&self, query: Query<'_>) -> Result<ScreenWeeklyReport, Error> {
        self.source.read(query.path, query.fx_path)
    }
}
