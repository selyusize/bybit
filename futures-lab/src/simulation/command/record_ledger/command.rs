use crate::simulation::entity::ledger::{Ledger, LedgerEvent};

pub(crate) struct Command<'a, J> {
    pub ledger: &'a mut Ledger,
    pub journal: &'a mut J,
    pub event: LedgerEvent,
}
