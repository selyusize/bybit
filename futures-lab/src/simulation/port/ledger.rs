use crate::{Error, simulation::entity::ledger::LedgerEntry};

pub(crate) trait Journal {
    fn ensure_ready(&self) -> Result<(), Error>;
    fn append(&mut self, entry: &LedgerEntry) -> Result<(), Error>;
}
