use super::Command;
use crate::{
    Error,
    simulation::{
        entity::ledger::{LedgerOutcome, Prepared},
        port::ledger::Journal,
    },
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle<J: Journal>(
        &self,
        command: Command<'_, J>,
    ) -> Result<LedgerOutcome, Error> {
        command.journal.ensure_ready()?;
        match command.ledger.prepare(command.event)? {
            Prepared::Duplicate(ordinal) => Ok(LedgerOutcome::Duplicate { ordinal }),
            Prepared::New(change) => {
                let ordinal = change.entry.row.ordinal;
                command.journal.append(&change.entry)?;
                command.ledger.commit(*change);
                Ok(LedgerOutcome::Applied { ordinal })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LedgerEntry, LedgerEvent, LedgerSpec, PositionSide, simulation::entity::ledger::Ledger,
    };
    use rust_decimal::Decimal;

    struct TestJournal {
        fail: bool,
        rows: Vec<LedgerEntry>,
    }

    impl Journal for TestJournal {
        fn ensure_ready(&self) -> Result<(), Error> {
            Ok(())
        }
        fn append(&mut self, entry: &LedgerEntry) -> Result<(), Error> {
            if self.fail {
                return Err(Error::LedgerStorage);
            }
            self.rows.push(entry.clone());
            Ok(())
        }
    }

    #[test]
    fn failed_append_does_not_commit_balance_or_fill_identity() {
        let mut ledger = Ledger::new(LedgerSpec {
            run_id: "run".into(),
            account_id: "account".into(),
            symbol: "BTCUSDT".into(),
            initial_balance: Decimal::from(100),
        })
        .unwrap();
        let event = LedgerEvent::OpenFill {
            position_epoch: 1,
            intent_id: "intent".into(),
            fill_id: "fill".into(),
            side: PositionSide::Long,
            quantity: Decimal::new(1, 2),
            price: Decimal::from(2000),
            fee_rate: Decimal::new(55, 5),
            collateral: Decimal::from(20),
            close_reserve: Decimal::new(2, 2),
            effective_at_ms: 100,
            available_at_ms: 101,
        };
        let mut journal = TestJournal {
            fail: true,
            rows: vec![],
        };
        let before = ledger.view().clone();
        let pin = ledger.pin();
        assert!(matches!(
            Handler.handle(Command {
                ledger: &mut ledger,
                journal: &mut journal,
                event: event.clone()
            }),
            Err(Error::LedgerStorage)
        ));
        assert_eq!(ledger.view(), &before);
        assert_eq!(ledger.pin(), pin);
        assert!(ledger.entries().is_empty());
        journal.fail = false;
        assert_eq!(
            Handler
                .handle(Command {
                    ledger: &mut ledger,
                    journal: &mut journal,
                    event: event.clone()
                })
                .unwrap(),
            LedgerOutcome::Applied { ordinal: 1 }
        );
        assert_eq!(
            Handler
                .handle(Command {
                    ledger: &mut ledger,
                    journal: &mut journal,
                    event
                })
                .unwrap(),
            LedgerOutcome::Duplicate { ordinal: 1 }
        );
        assert_eq!(journal.rows, ledger.entries());
    }
}
