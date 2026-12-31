use futures_lab::{
    LedgerPin, LedgerSpec, LimitHalt, LimitObservation, LimitSpec, LimitValuation, create_ledger,
    create_limits, open_limits,
};
use rust_decimal::Decimal;
use tempfile::tempdir;

const DAY: u64 = 86_400_000;
const START: u64 = 21_000 * DAY;
const WEEK_ANCHOR: u64 = START - 10 * 3_600_000;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn spec() -> LedgerSpec {
    LedgerSpec {
        run_id: "limits-run".into(),
        account_id: "virtual-account".into(),
        symbol: "ETHUSDT".into(),
        initial_balance: d("100"),
    }
}

fn configuration() -> LimitSpec {
    LimitSpec {
        ledger: spec(),
        start_ms: START,
        week_anchor_ms: WEEK_ANCHOR,
        max_valuation_age_ms: 500,
    }
}

fn observation(
    id: &str,
    at: u64,
    equity: &str,
    pin: &LedgerPin,
    reconciled: bool,
) -> LimitObservation {
    LimitObservation {
        id: id.into(),
        decision_ms: at,
        valuation: Some(LimitValuation {
            equity: d(equity),
            effective_at_ms: at,
            available_at_ms: at,
            receipt: format!("synthetic-{id}"),
            ledger_pin: pin.clone(),
        }),
        reconciled,
    }
}

#[test]
fn restart_cannot_clear_drawdown() {
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    assert!(!limits.financial_ready());
    limits
        .apply(observation("ready", START, "100", &pin, true))
        .unwrap();
    assert!(limits.financial_ready());
    limits
        .apply(observation("peak", START + 1, "120", &pin, false))
        .unwrap();
    limits
        .apply(observation(
            "before-edge",
            START + 2,
            "114.000001",
            &pin,
            false,
        ))
        .unwrap();
    assert!(limits.financial_ready());
    limits
        .apply(observation("edge", START + 3, "114", &pin, false))
        .unwrap();
    assert_eq!(limits.state().high_water, d("120"));
    assert_eq!(limits.state().halt_reasons, vec![LimitHalt::Drawdown]);
    assert!(!limits.financial_ready());
    let saved = limits.pin();
    let state = limits.state().clone();
    drop(limits);
    let mut resumed = open_limits(&path, &saved).unwrap();
    assert_eq!(*resumed.state(), state);
    assert!(!resumed.financial_ready());
    resumed
        .apply(observation("new-day", START + DAY, "130", &pin, true))
        .unwrap();
    assert_eq!(resumed.state().high_water, d("130"));
    assert_eq!(resumed.state().halt_reasons, vec![LimitHalt::Drawdown]);
    assert!(!resumed.financial_ready());
}

#[test]
fn daily_and_anchored_weekly_limits_latch_on_equality_and_roll_independently() {
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .apply(observation("ready", START, "100", &pin, true))
        .unwrap();
    limits
        .apply(observation("near-day", START + 1, "99.000001", &pin, false))
        .unwrap();
    assert!(limits.financial_ready());
    limits
        .apply(observation("day-edge", START + 2, "99", &pin, false))
        .unwrap();
    assert!(limits.state().day.loss_latched);
    assert!(!limits.state().week.loss_latched);
    limits
        .apply(observation("day-recovery", START + 3, "100", &pin, true))
        .unwrap();
    assert!(!limits.financial_ready());
    assert!(limits.state().day.loss_latched);
    let at = START + DAY;
    limits
        .apply(observation("day-boundary", at, "100", &pin, false))
        .unwrap();
    assert_eq!(limits.state().day.baseline, Some(d("100")));
    assert!(!limits.state().day.loss_latched);
    assert!(limits.state().day.awaiting_reconciliation);
    limits
        .apply(observation("day-reconcile", at + 1, "100", &pin, true))
        .unwrap();
    assert!(limits.financial_ready());
    limits
        .apply(observation("near-week", at + 2, "98.000001", &pin, false))
        .unwrap();
    assert!(!limits.state().week.loss_latched);
    limits
        .apply(observation("week-edge", at + 3, "98", &pin, false))
        .unwrap();
    assert!(limits.state().week.loss_latched);
    assert!(limits.state().day.loss_latched);
    limits
        .apply(observation("next-day", START + 2 * DAY, "100", &pin, true))
        .unwrap();
    assert!(!limits.state().day.locked());
    assert!(limits.state().week.loss_latched);
    assert!(!limits.financial_ready());
    let week = WEEK_ANCHOR + 7 * DAY;
    limits
        .apply(observation("new-week", week, "100", &pin, true))
        .unwrap();
    assert_eq!(limits.state().week.start_ms, week);
    assert_eq!(limits.state().week.baseline, Some(d("100")));
    assert!(!limits.state().week.locked());
    assert!(limits.state().day.locked());
    assert_eq!(limits.state().day.baseline, None);
    limits
        .apply(observation(
            "day-after-week",
            START + 7 * DAY,
            "100",
            &pin,
            true,
        ))
        .unwrap();
    assert!(limits.financial_ready());
}

#[test]
fn missing_boundary_is_not_filled_by_a_later_equity_and_delayed_boundary_is_explicit() {
    use futures_lab::LimitTechnical;
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .apply(observation("start", START, "100", &pin, true))
        .unwrap();
    assert!(limits.state().week.partial_run_start);
    let next = START + DAY;
    let mut delayed = observation("boundary-delayed", next + 400, "100", &pin, true);
    delayed.valuation.as_mut().unwrap().effective_at_ms = next;
    limits.apply(delayed).unwrap();
    assert_eq!(limits.state().day.baseline_effective_ms, Some(next));
    assert_eq!(
        limits.state().day.baseline_receipt.as_deref(),
        Some("synthetic-boundary-delayed")
    );
    assert!(limits.financial_ready());
    let missed = START + 2 * DAY;
    limits
        .apply(observation(
            "late-without-boundary",
            missed + 1,
            "100",
            &pin,
            true,
        ))
        .unwrap();
    assert_eq!(limits.state().day.baseline, None);
    assert!(!limits.financial_ready());
    let mut stale = observation("retroactive", missed + 2, "200", &pin, true);
    stale.valuation.as_mut().unwrap().effective_at_ms = missed;
    limits.apply(stale).unwrap();
    assert_eq!(
        limits.state().technical,
        Some(LimitTechnical::StaleValuation)
    );
    assert_eq!(limits.state().day.baseline, None);
    assert_eq!(limits.state().high_water, d("100"));
    limits
        .apply(observation(
            "new-clean-boundary",
            START + 3 * DAY,
            "100",
            &pin,
            true,
        ))
        .unwrap();
    assert!(limits.financial_ready());
    assert!(limits.state().unknown_valuation_seen);
}

#[test]
fn missing_stale_and_conflicting_evidence_does_not_authorize_new_risk() {
    use futures_lab::LimitTechnical;
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    limits
        .apply(observation("start", START, "100", &pin, true))
        .unwrap();
    limits
        .apply(LimitObservation {
            id: "unknown".into(),
            decision_ms: START + 1,
            valuation: None,
            reconciled: true,
        })
        .unwrap();
    assert_eq!(limits.state().current_equity, None);
    assert_eq!(
        limits.state().technical,
        Some(LimitTechnical::MissingValuation)
    );
    limits
        .apply(observation("not-reconciled", START + 2, "101", &pin, false))
        .unwrap();
    assert_eq!(limits.state().high_water, d("101"));
    assert!(!limits.financial_ready());
    limits
        .apply(observation("reconcile", START + 3, "101", &pin, true))
        .unwrap();
    assert!(limits.financial_ready());
    let mut stale = observation("stale", START + 504, "200", &pin, true);
    stale.valuation.as_mut().unwrap().effective_at_ms = START + 3;
    limits.apply(stale).unwrap();
    assert_eq!(
        limits.state().technical,
        Some(LimitTechnical::StaleValuation)
    );
    assert_eq!(limits.state().high_water, d("101"));
    assert!(!limits.financial_ready());
    let mut future = observation("future", START + 505, "200", &pin, true);
    future.valuation.as_mut().unwrap().available_at_ms += 1;
    limits.apply(future).unwrap();
    assert_eq!(
        limits.state().technical,
        Some(LimitTechnical::InvalidValuation)
    );
    let mut fork = pin.clone();
    fork.journal_sha256 = "a".repeat(64);
    limits
        .apply(observation("fork", START + 506, "101", &fork, true))
        .unwrap();
    assert_eq!(limits.state().halt_reasons, vec![LimitHalt::LedgerConflict]);
    let checkpoint = limits.pin();
    drop(limits);
    let mut limits = open_limits(&path, &checkpoint).unwrap();
    limits
        .apply(observation("legitimate", START + 507, "101", &pin, true))
        .unwrap();
    assert!(!limits.financial_ready());
    assert_eq!(limits.state().halt_reasons, vec![LimitHalt::LedgerConflict]);
}

#[test]
fn duplicates_conflicts_and_storage_prefix_are_durable() {
    use futures_lab::{Error, LimitOutcome};
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    let first = observation("start", START, "100", &pin, true);
    assert_eq!(
        limits.apply(first.clone()).unwrap(),
        LimitOutcome::Applied { ordinal: 1 }
    );
    assert_eq!(
        limits.apply(first.clone()).unwrap(),
        LimitOutcome::Duplicate { ordinal: 1 }
    );
    let prefix = limits.pin();
    let mut changed = first.clone();
    changed.valuation.as_mut().unwrap().equity = d("200");
    assert_eq!(
        limits.apply(changed.clone()).unwrap(),
        LimitOutcome::Conflict { ordinal: 2 }
    );
    assert_eq!(
        limits.apply(changed).unwrap(),
        LimitOutcome::Duplicate { ordinal: 2 }
    );
    assert_eq!(limits.state().high_water, d("100"));
    assert_eq!(
        limits.state().halt_reasons,
        vec![LimitHalt::ObservationConflict]
    );
    let last = limits.pin();
    let expected = limits.entries().to_vec();
    drop(limits);
    let mut resumed = open_limits(&path, &prefix).unwrap();
    assert_eq!(resumed.pin(), last);
    assert_eq!(resumed.entries(), expected.as_slice());
    assert_eq!(
        resumed.apply(first).unwrap(),
        LimitOutcome::Duplicate { ordinal: 1 }
    );
    assert!(!resumed.financial_ready());
    drop(resumed);
    let full = std::fs::read(&path).unwrap();
    let mut lines = full.split_inclusive(|b| *b == b'\n').collect::<Vec<_>>();
    lines.pop();
    std::fs::write(&path, lines.concat()).unwrap();
    assert!(matches!(
        open_limits(&path, &last),
        Err(Error::LimitsIntegrity)
    ));
    let mut damaged = full;
    let p = damaged.windows(7).position(|w| w == b"conflic").unwrap();
    damaged[p] = b'x';
    std::fs::write(&path, damaged).unwrap();
    assert!(matches!(
        open_limits(&path, &prefix),
        Err(Error::LimitsIntegrity)
    ));
}

#[test]
fn reboot_of_healthy_state_requires_a_new_reconciliation_and_storage_disappearance_blocks() {
    use futures_lab::{Error, LimitOutcome};
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    let first = observation("first", START, "100", &pin, true);
    limits.apply(first.clone()).unwrap();
    let saved = limits.pin();
    drop(limits);
    let mut limits = open_limits(&path, &saved).unwrap();
    assert!(limits.state().financial_ready());
    assert!(!limits.financial_ready());
    assert_eq!(
        limits.apply(first).unwrap(),
        LimitOutcome::Duplicate { ordinal: 1 }
    );
    assert!(!limits.financial_ready());
    limits
        .apply(observation("normal", START + 1, "100", &pin, false))
        .unwrap();
    assert!(!limits.financial_ready());
    limits
        .apply(observation("sync", START + 2, "100", &pin, true))
        .unwrap();
    assert!(limits.financial_ready());
    let saved = limits.pin();
    std::fs::rename(&path, dir.path().join("detached.ndjson")).unwrap();
    assert!(!limits.financial_ready());
    assert!(matches!(
        limits.apply(observation("lost", START + 3, "95", &pin, true)),
        Err(Error::LimitsStorage)
    ));
    assert_eq!(limits.pin(), saved);
    assert!(limits.requires_recovery());
    assert!(!limits.financial_ready());
}

#[test]
fn zero_equity_halts_and_cannot_recover_by_new_valuation() {
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .apply(observation("start", START, "100", &pin, true))
        .unwrap();
    limits
        .apply(observation("zero", START + 1, "0", &pin, true))
        .unwrap();
    assert_eq!(
        limits.state().halt_reasons,
        vec![LimitHalt::CapitalExhausted, LimitHalt::Drawdown]
    );
    assert!(!limits.financial_ready());
    limits
        .apply(observation("later", START + DAY, "200", &pin, true))
        .unwrap();
    assert!(!limits.financial_ready());
}

#[test]
fn continuous_and_reopened_history_have_identical_state_and_chain() {
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let pin = ledger.pin();
    let continuous_path = dir.path().join("continuous.ndjson");
    let reopened_path = dir.path().join("reopened.ndjson");
    let mut continuous = create_limits(&continuous_path, configuration()).unwrap();
    let mut reopened = create_limits(&reopened_path, configuration()).unwrap();
    let events = [
        observation("start", START, "100", &pin, true),
        observation("first", START + 1, "99", &pin, false),
        observation("boundary", START + DAY, "100", &pin, true),
        observation("peak", START + DAY + 1, "110", &pin, false),
        observation("drawdown", START + DAY + 2, "104.5", &pin, false),
    ];
    for (i, event) in events.into_iter().enumerate() {
        continuous.apply(event.clone()).unwrap();
        reopened.apply(event).unwrap();
        if i == 1 || i == 3 {
            let checkpoint = reopened.pin();
            drop(reopened);
            reopened = open_limits(&reopened_path, &checkpoint).unwrap();
            assert!(!reopened.financial_ready());
        }
    }
    assert_eq!(continuous.state(), reopened.state());
    assert_eq!(continuous.pin(), reopened.pin());
    assert_eq!(
        std::fs::read(continuous_path).unwrap(),
        std::fs::read(reopened_path).unwrap()
    );
}

#[test]
fn virtual_ledger_exit_valuation_carries_fees_once_and_pin_progresses() {
    use futures_lab::{LedgerEvent, LimitTechnical, PositionSide};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let initial_pin = ledger.pin();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .apply(observation("initial", START, "100", &initial_pin, true))
        .unwrap();
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: 1,
            intent_id: "open".into(),
            fill_id: "open-fill".into(),
            side: PositionSide::Long,
            quantity: d("1"),
            price: d("10"),
            fee_rate: d("0.00055"),
            collateral: d("10"),
            close_reserve: d("0.01"),
            effective_at_ms: START + 1,
            available_at_ms: START + 1,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: 1,
            intent_id: "open".into(),
            available_at_ms: START + 2,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::Mark {
            position_epoch: 1,
            mark_id: "current-mark".into(),
            price: d("9"),
            effective_at_ms: START + 3,
            available_at_ms: START + 3,
        })
        .unwrap();
    let view = ledger.view();
    let close_notional = view.open_quantity * d("8.99");
    let projected_equity = view.wallet_balance + close_notional
        - view.open_entry_notional
        - close_notional * d("0.00055");
    assert_eq!(projected_equity, d("98.9795555"));
    let current_pin = ledger.pin();
    limits
        .apply(observation(
            "value",
            START + 3,
            &projected_equity.to_string(),
            &current_pin,
            true,
        ))
        .unwrap();
    assert!(limits.state().day.loss_latched);
    assert!(!limits.state().week.loss_latched);
    assert_eq!(limits.state().last_ledger_pin, current_pin);
    limits
        .apply(observation(
            "old-ledger",
            START + 4,
            "200",
            &initial_pin,
            true,
        ))
        .unwrap();
    assert_eq!(
        limits.state().technical,
        Some(LimitTechnical::LedgerRegression)
    );
    assert_eq!(limits.state().high_water, d("100"));
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: 1,
            intent_id: "close".into(),
            fill_id: "closed".into(),
            quantity: d("1"),
            price: d("8.99"),
            fee_rate: d("0.00055"),
            effective_at_ms: START + 5,
            available_at_ms: START + 5,
        })
        .unwrap();
    assert_eq!(ledger.view().wallet_balance, projected_equity);
    assert_eq!(ledger.view().open_quantity, Decimal::ZERO);
    limits
        .apply(observation(
            "closed",
            START + 5,
            &ledger.view().wallet_balance.to_string(),
            &ledger.pin(),
            true,
        ))
        .unwrap();
    assert_eq!(limits.state().current_equity, Some(projected_equity));
    assert!(limits.state().day.loss_latched);
    assert!(!limits.financial_ready());
}
