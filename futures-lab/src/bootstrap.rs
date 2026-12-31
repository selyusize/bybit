use crate::{
    Error, Report,
    cli::action::goal::Action,
    infrastructure::goal_scenario_file::FileSource,
    simulation::{command::calculate_goal::Handler, query::read_goal_scenario::Fetcher},
};
use std::ffi::OsString;
use std::path::PathBuf;

pub fn run(args: impl IntoIterator<Item = OsString>) -> Result<Report, Error> {
    let mut args = args.into_iter();
    match (args.next(), args.next(), args.next()) {
        (Some(mode), Some(path), None) if mode == "goal" => {
            let action = Action::new(Fetcher::new(Box::new(FileSource)), Handler);
            action.handle(PathBuf::from(path))
        }
        _ => Err(Error::Usage),
    }
}

pub async fn read_market(
    origin: &str,
    archive_dir: &std::path::Path,
    symbol: &str,
    max_age_ms: u64,
    clock: impl Fn() -> u64 + Send + Sync,
) -> Result<crate::MarketSnapshot, Error> {
    use crate::{
        infrastructure::bybit::PublicSource,
        simulation::command::accept_market::{Command, Handler},
    };
    let source = PublicSource::new(origin, archive_dir, clock)?;
    Handler::new(source)
        .handle(Command { symbol, max_age_ms })
        .await
}
