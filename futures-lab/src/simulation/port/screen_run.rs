use crate::{
    Error,
    simulation::entity::screen_run::{Row, Scenario, ScreenJournalSeal, ScreenRunSummary},
};
use std::path::Path;

pub(crate) trait ScenarioSource {
    fn read(&self, path: &Path) -> Result<Scenario, Error>;
}

pub(crate) trait Journal {
    fn append(&mut self, row: Row<'_>) -> Result<(), Error>;
    fn seal(self, summary: ScreenRunSummary) -> Result<ScreenJournalSeal, Error>;
}

pub(crate) trait ReportSource {
    fn read(&self, path: &Path, fx_path: Option<&Path>)
    -> Result<crate::ScreenWeeklyReport, Error>;
}
