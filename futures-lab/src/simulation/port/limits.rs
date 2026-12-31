use crate::{Error, simulation::entity::limits::LimitEntry};

pub(crate) trait Journal {
    fn ensure_ready(&self) -> Result<(), Error>;
    fn append(&mut self, entry: &LimitEntry) -> Result<(), Error>;
}
