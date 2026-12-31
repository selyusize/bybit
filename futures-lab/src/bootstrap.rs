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
