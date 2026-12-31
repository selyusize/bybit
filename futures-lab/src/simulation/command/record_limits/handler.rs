use super::Command;
use crate::{
    Error,
    simulation::{
        entity::limits::{LimitOutcome, Prepared},
        port::limits::Journal,
    },
};

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle<J: Journal>(
        &self,
        command: Command<'_, J>,
    ) -> Result<LimitOutcome, Error> {
        command.journal.ensure_ready()?;
        match command.book.prepare(command.observation)? {
            Prepared::Duplicate(ordinal) => Ok(LimitOutcome::Duplicate { ordinal }),
            Prepared::New(change) => {
                let ordinal = change.entry.row.ordinal;
                let conflict = change.entry.row.conflict;
                command.journal.append(&change.entry)?;
                command.book.commit(*change);
                Ok(if conflict {
                    LimitOutcome::Conflict { ordinal }
                } else {
                    LimitOutcome::Applied { ordinal }
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LedgerSpec, LimitEntry, LimitObservation, LimitSpec, LimitValuation,
        simulation::entity::{ledger::Ledger, limits::LimitBook},
    };
    use rust_decimal::Decimal;

    struct TestJournal {
        fail: bool,
        rows: Vec<LimitEntry>,
    }

    impl Journal for TestJournal {
        fn ensure_ready(&self) -> Result<(), Error> {
            Ok(())
        }

        fn append(&mut self, entry: &LimitEntry) -> Result<(), Error> {
            if self.fail {
                return Err(Error::LimitsStorage);
            }
            self.rows.push(entry.clone());
            Ok(())
        }
    }

    #[test]
    fn failed_append_neither_updates_limit_nor_consumes_observation_identity() {
        let ledger_spec = LedgerSpec {
            run_id: "run".into(),
            account_id: "account".into(),
            symbol: "ETHUSDT".into(),
            initial_balance: Decimal::from(100),
        };
        let ledger = Ledger::new(ledger_spec.clone()).unwrap();
        let mut book = LimitBook::new(LimitSpec {
            ledger: ledger_spec,
            start_ms: 100,
            week_anchor_ms: 100,
            max_valuation_age_ms: 100,
        })
        .unwrap();
        let observation = LimitObservation {
            id: "breach".into(),
            decision_ms: 100,
            reconciled: true,
            checked_ledger_pin: None,
            position_event: None,
            valuation: Some(LimitValuation {
                equity: Decimal::from(95),
                effective_at_ms: 100,
                available_at_ms: 100,
                receipt: "fixture".into(),
                ledger_pin: ledger.pin(),
                derived: None,
            }),
        };
        let before = book.state().clone();
        let pin = book.pin();
        let mut journal = TestJournal {
            fail: true,
            rows: vec![],
        };
        assert!(matches!(
            Handler.handle(Command {
                book: &mut book,
                journal: &mut journal,
                observation: observation.clone()
            }),
            Err(Error::LimitsStorage)
        ));
        assert_eq!(book.state(), &before);
        assert_eq!(book.pin(), pin);
        journal.fail = false;
        assert_eq!(
            Handler
                .handle(Command {
                    book: &mut book,
                    journal: &mut journal,
                    observation
                })
                .unwrap(),
            LimitOutcome::Applied { ordinal: 1 }
        );
        assert_eq!(journal.rows, book.entries());
        assert_eq!(book.state().halt_reasons, vec![crate::LimitHalt::Drawdown]);
    }
}
