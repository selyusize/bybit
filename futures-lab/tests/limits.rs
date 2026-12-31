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
            derived: None,
        }),
        reconciled,
        checked_ledger_pin: None,
        position_event: None,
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
            checked_ledger_pin: None,
            position_event: None,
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

fn market_spec() -> futures_lab::InstrumentSpec {
    futures_lab::InstrumentSpec {
        symbol: "ETHUSDT".into(),
        contract_type: "LinearPerpetual".into(),
        status: "Trading".into(),
        quote_coin: "USDT".into(),
        settle_coin: "USDT".into(),
        launch_time_ms: START - DAY,
        delivery_time_ms: 0,
        min_price: d("0.01"),
        max_price: d("100000"),
        tick_size: d("0.01"),
        min_qty: d("0.1"),
        qty_step: d("0.1"),
        min_notional: d("1"),
        max_market_qty: d("100"),
        min_leverage: d("1"),
        max_leverage: d("50"),
        leverage_step: d("0.01"),
        funding_interval_minutes: 480,
        upper_funding_rate: d("0.001"),
        lower_funding_rate: d("-0.001"),
    }
}

fn market_terms() -> futures_lab::TradingTerms {
    use futures_lab::{EvidenceKind, FeeRates, TermVersion, TradingTerms};
    let mut terms = TradingTerms::new("ETHUSDT").unwrap();
    terms
        .append_fee(TermVersion {
            revision: 1,
            effective_from_ms: START,
            effective_until_ms: START + DAY,
            available_at_ms: START,
            source_ref: "fee-fixture".into(),
            evidence: EvidenceKind::Scenario,
            value: FeeRates {
                maker_rate: Decimal::ZERO,
                taker_rate: d("0.00055"),
            },
        })
        .unwrap();
    terms
}

fn opened(ledger: &mut futures_lab::LedgerSession, side: futures_lab::PositionSide) {
    use futures_lab::LedgerEvent;
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: 1,
            intent_id: "open".into(),
            fill_id: "open-fill".into(),
            side,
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
            mark_id: "mark".into(),
            price: d("9"),
            effective_at_ms: START + 3,
            available_at_ms: START + 3,
        })
        .unwrap();
}

#[test]
fn verified_ledger_valuation_uses_current_depth_and_fee_once() {
    use futures_lab::{BookEvidence, BookLevel, ExitValuationMarket, PositionSide, Stamp};
    for (side, expected, exit) in [
        (PositionSide::Long, "98.9795555", "8.99"),
        (PositionSide::Short, "100.969539", "9.02"),
    ] {
        let dir = tempdir().unwrap();
        let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
        let path = dir.path().join("limits.ndjson");
        let mut limits = create_limits(&path, configuration()).unwrap();
        limits
            .observe_ledger(&ledger, "first", START, true, None)
            .unwrap();
        assert!(limits.verified_financial_ready_at(&ledger, START));
        assert!(!limits.verified_financial_ready_at(&ledger, START + 1));
        opened(&mut ledger, side);
        assert!(!limits.verified_financial_ready_at(&ledger, START));
        let market_spec = market_spec();
        let terms = market_terms();
        let stamp = Stamp {
            effective_at_ms: START,
            available_at_ms: START,
            raw_sha256: "a".repeat(64),
            receipt: "spec".into(),
        };
        let bids = [BookLevel {
            price: d("9"),
            quantity: d("1"),
        }];
        let asks = [BookLevel {
            price: d("9.01"),
            quantity: d("1"),
        }];
        let market = ExitValuationMarket {
            spec: &market_spec,
            stamp: &stamp,
            terms: &terms,
            book: BookEvidence {
                symbol: "ETHUSDT",
                effective_at_ms: START + 3,
                available_at_ms: START + 3,
                receipt: "book",
                bids: &bids,
                asks: &asks,
            },
            profile: futures_lab::CostProfile::Baseline,
        };
        limits
            .observe_ledger(&ledger, "open", START + 3, true, Some(market))
            .unwrap();
        assert_eq!(limits.state().current_equity, Some(d(expected)));
        let v = limits.state().last_valuation.as_ref().unwrap();
        assert_eq!(
            v.derived.as_ref().unwrap().exit.as_ref().unwrap().price,
            d(exit)
        );
        assert_eq!(
            v.derived.as_ref().unwrap().mark_equity,
            ledger.view().mark_equity
        );
        assert_eq!(v.ledger_pin, ledger.pin());
        assert_eq!(limits.entries()[0].row.version, 2);
        let pin = limits.pin();
        drop(limits);
        let mut limits = open_limits(&path, &pin).unwrap();
        assert!(!limits.verified_financial_ready_at(&ledger, START + 3));
        limits
            .observe_ledger(&ledger, "resync", START + 4, true, Some(market))
            .unwrap();
        assert_eq!(limits.state().current_equity, Some(d(expected)));
        let shallow = [BookLevel {
            price: d("9"),
            quantity: d("0.1"),
        }];
        let shallow_asks = [BookLevel {
            price: d("9.01"),
            quantity: d("0.1"),
        }];
        let shallow_market = ExitValuationMarket {
            book: BookEvidence {
                bids: &shallow,
                asks: &shallow_asks,
                ..market.book
            },
            ..market
        };
        limits
            .observe_ledger(&ledger, "shallow", START + 5, true, Some(shallow_market))
            .unwrap();
        assert_eq!(limits.state().current_equity, None);
        assert!(!limits.verified_financial_ready_at(&ledger, START + 5));
        limits
            .observe_ledger(&ledger, "stale", START + 504, true, Some(market))
            .unwrap();
        assert_eq!(limits.state().current_equity, None);
    }
}

#[test]
fn verified_ledger_valuation_cannot_accept_a_fork_or_future_or_detached_file() {
    use futures_lab::{Error, PositionSide};
    let dir = tempdir().unwrap();
    let file = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&file, spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .observe_ledger(&ledger, "first", START, true, None)
        .unwrap();
    let mut different_spec = spec();
    different_spec.run_id = "other".into();
    let other = create_ledger(&dir.path().join("other.ndjson"), different_spec).unwrap();
    assert!(matches!(
        limits.observe_ledger(&other, "other", START + 1, true, None),
        Err(Error::LimitsIntegrity)
    ));
    assert!(!limits.verified_financial_ready_at(&ledger, START));
    opened(&mut ledger, PositionSide::Long);
    limits
        .observe_ledger(&ledger, "future", START + 2, true, None)
        .unwrap();
    assert_eq!(limits.state().current_equity, None);
    std::fs::rename(&file, dir.path().join("detached")).unwrap();
    assert!(matches!(
        limits.observe_ledger(&ledger, "gone", START + 4, true, None),
        Err(Error::LimitsIntegrity)
    ));
    assert!(!limits.verified_financial_ready_at(&ledger, START + 4));
}

#[test]
fn legacy_prefix_remains_byte_compatible_but_cannot_authorize_verified_risk() {
    use futures_lab::{Error, LimitPin};
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let path = dir.path().join("limits.ndjson");
    let bytes = include_bytes!("fixtures/limits-v1.ndjson");
    std::fs::write(&path, bytes).unwrap();
    let legacy = LimitPin {
        rows: 1,
        journal_sha256: "c6bfd994cd26032123b6d3feb3498374afa9e18e87836376d698982a38229831".into(),
    };
    let mut limits = open_limits(&path, &legacy).unwrap();
    assert_eq!(limits.pin(), legacy);
    limits
        .observe_ledger(&ledger, "derived", START + 1, true, None)
        .unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(bytes));
    assert_eq!(limits.entries()[0].row.version, 1);
    assert_eq!(limits.entries()[1].row.version, 2);
    assert_eq!(limits.state().high_water, d("100"));
    assert!(!limits.verified_financial_ready_at(&ledger, START + 1));
    let forged = limits.entries()[1].row.observation.clone();
    assert!(matches!(limits.apply(forged), Err(Error::InvalidLimits)));
    let pin = limits.pin();
    drop(limits);
    let reopened = open_limits(&path, &legacy).unwrap();
    assert_eq!(reopened.pin(), pin);
}

#[test]
fn a_missing_valuation_still_pins_the_visible_ledger_prefix() {
    use futures_lab::{Error, PositionSide};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut fork = create_ledger(&dir.path().join("fork.ndjson"), spec()).unwrap();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    limits
        .observe_ledger(&ledger, "first", START, true, None)
        .unwrap();
    opened(&mut ledger, PositionSide::Long);
    opened(&mut fork, PositionSide::Short);
    limits
        .observe_ledger(&ledger, "missing", START + 3, true, None)
        .unwrap();
    assert_eq!(limits.state().last_ledger_pin, ledger.pin());
    assert_eq!(limits.state().current_equity, None);
    let pin = limits.pin();
    drop(limits);
    let mut limits = open_limits(&path, &pin).unwrap();
    assert!(matches!(
        limits.observe_ledger(&fork, "fork", START + 4, true, None),
        Err(Error::LimitsIntegrity)
    ));
    assert_eq!(limits.pin(), pin);
    assert!(!limits.verified_financial_ready_at(&ledger, START + 4));
}

#[test]
fn only_fresh_reconciled_derived_observation_is_ready_even_for_flat_ledger() {
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .observe_ledger(&ledger, "first", START, true, None)
        .unwrap();
    assert!(limits.verified_financial_ready_at(&ledger, START));
    limits
        .observe_ledger(&ledger, "not-reconciled", START + 1, false, None)
        .unwrap();
    assert!(!limits.verified_financial_ready_at(&ledger, START + 1));
    limits
        .observe_ledger(&ledger, "reconciled", START + 2, true, None)
        .unwrap();
    assert!(limits.verified_financial_ready_at(&ledger, START + 2));
    limits
        .apply(observation("raw", START + 3, "100", &ledger.pin(), true))
        .unwrap();
    limits
        .observe_ledger(&ledger, "reconciled-after-raw", START + 4, true, None)
        .unwrap();
    assert!(!limits.verified_financial_ready_at(&ledger, START + 4));
}

#[test]
fn verified_valuation_after_funding_and_partial_close_matches_final_virtual_wallet() {
    use futures_lab::{
        BookEvidence, BookLevel, CostProfile, ExitValuationMarket, FundingMark, LedgerEvent,
        PositionSide, SettledFunding, Stamp, TradingTerms,
    };
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    limits
        .observe_ledger(&ledger, "first", START, true, None)
        .unwrap();
    opened(&mut ledger, PositionSide::Long);
    let at = START + 10_000;
    ledger
        .apply(LedgerEvent::SettleFunding {
            position_epoch: 1,
            symbol: "ETHUSDT".into(),
            settled: SettledFunding {
                settlement_ms: at,
                settled_rate: d("0.001"),
                available_at_ms: at + 1,
                receipt: "funding-fixture".into(),
            },
            mark: FundingMark {
                price: d("9"),
                effective_at_ms: at,
                available_at_ms: at + 1,
                source_ref: "funding-mark".into(),
            },
            fills_complete_through_ms: at + 5000,
            available_at_ms: at + 5001,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: 1,
            intent_id: "partial".into(),
            fill_id: "fill-partial".into(),
            quantity: d("0.4"),
            price: d("9.5"),
            fee_rate: d("0.00055"),
            effective_at_ms: at + 5002,
            available_at_ms: at + 5002,
        })
        .unwrap();
    assert_eq!(ledger.view().funding_net, d("-0.009"));
    assert_eq!(ledger.view().wallet_balance, d("99.78341"));
    assert_eq!(ledger.view().open_entry_notional, d("6"));
    assert_eq!(ledger.view().open_quantity, d("0.6"));
    let market_spec = market_spec();
    let terms = market_terms();
    let missing_terms = TradingTerms::new("ETHUSDT").unwrap();
    let now = at + 5003;
    let stamp = Stamp {
        effective_at_ms: now,
        available_at_ms: now,
        raw_sha256: "b".repeat(64),
        receipt: "spec".into(),
    };
    let bids = [BookLevel {
        price: d("9"),
        quantity: d("0.6"),
    }];
    let asks = [BookLevel {
        price: d("9.01"),
        quantity: d("1"),
    }];
    let market = ExitValuationMarket {
        spec: &market_spec,
        stamp: &stamp,
        terms: &terms,
        book: BookEvidence {
            symbol: "ETHUSDT",
            effective_at_ms: now,
            available_at_ms: now,
            receipt: "post-partial",
            bids: &bids,
            asks: &asks,
        },
        profile: CostProfile::Baseline,
    };
    limits
        .observe_ledger(&ledger, "no-mark", now, true, Some(market))
        .unwrap();
    assert_eq!(limits.state().current_equity, None);
    ledger
        .apply(LedgerEvent::Mark {
            position_epoch: 1,
            mark_id: "after-partial".into(),
            price: d("9"),
            effective_at_ms: now,
            available_at_ms: now,
        })
        .unwrap();
    limits
        .observe_ledger(
            &ledger,
            "no-fee",
            now,
            true,
            Some(ExitValuationMarket {
                terms: &missing_terms,
                ..market
            }),
        )
        .unwrap();
    assert_eq!(limits.state().current_equity, None);
    limits
        .observe_ledger(&ledger, "priced", now, true, Some(market))
        .unwrap();
    let expected = d("99.1744433");
    assert_eq!(limits.state().current_equity, Some(expected));
    assert!(limits.verified_financial_ready_at(&ledger, now));
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: 1,
            intent_id: "final".into(),
            fill_id: "fill-final".into(),
            quantity: d("0.6"),
            price: d("8.99"),
            fee_rate: d("0.00055"),
            effective_at_ms: now + 1,
            available_at_ms: now + 1,
        })
        .unwrap();
    assert!(!limits.verified_financial_ready_at(&ledger, now));
    limits
        .observe_ledger(&ledger, "flat", now + 1, true, None)
        .unwrap();
    assert_eq!(ledger.view().wallet_balance, expected);
    assert_eq!(limits.state().current_equity, Some(expected));
}

fn gate_candidate(
    signal: u64,
) -> (
    futures_lab::ProtectionSession,
    futures_lab::ProtectionReport,
) {
    gate_candidate_with(signal, None)
}

fn gate_candidate_with(
    signal: u64,
    prior: Option<futures_lab::ProtectionSession>,
) -> (
    futures_lab::ProtectionSession,
    futures_lab::ProtectionReport,
) {
    gate_candidate_side(signal, prior, false)
}

fn gate_candidate_side(
    signal: u64,
    prior: Option<futures_lab::ProtectionSession>,
    short: bool,
) -> (
    futures_lab::ProtectionSession,
    futures_lab::ProtectionReport,
) {
    use futures_lab::{
        Candle, CandleInterval, CandleKind, CandleValues, DatasetAvailability, PriceEvidence,
        ProtectionAction, ProtectionEvent, ProtectionObservation, TrendExposure, TrendInput,
        create_protection, create_trend,
    };
    const HOUR: u64 = 3_600_000;
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    let mut last = None;
    for i in 0..21 {
        let start_ms = signal - (21 - i) * HOUR;
        let (high, low, close) = if i == 20 && short {
            ("9.95", "9.8", "9.8")
        } else if i == 20 {
            ("10.1", "9.95", "10.1")
        } else {
            ("10", "9.9", "9.95")
        };
        let candle = Candle {
            start_ms,
            effective_at_ms: start_ms + HOUR,
            available_at_ms: start_ms + HOUR + 100,
            values: CandleValues {
                open: d(close),
                high: d(high),
                low: d(low),
                close: d(close),
                volume_base: Some(d("1")),
                turnover_quote: Some(d("10")),
            },
            receipt: format!("bar-{start_ms}"),
        };
        last = Some(
            trend
                .observe(TrendInput {
                    symbol: "ETHUSDT",
                    kind: CandleKind::Contract,
                    interval: CandleInterval::Hour,
                    finalized: true,
                    candle: &candle,
                    decision_at_ms: candle.available_at_ms,
                    exposure: TrendExposure::Flat,
                })
                .unwrap(),
        );
    }
    let report = last.unwrap();
    let now = report.decision_at_ms;
    let mut protection = prior.unwrap_or_else(|| {
        create_protection(
            "ETHUSDT",
            DatasetAvailability::SyntheticFixture,
            d("0.01"),
            500,
        )
        .unwrap()
    });
    let mark = PriceEvidence {
        symbol: "ETHUSDT",
        price: d(if short { "9.8" } else { "10.1" }),
        effective_at_ms: now,
        available_at_ms: now,
        receipt: "entry-mark",
    };
    let report = protection
        .apply(ProtectionEvent::Observe(ProtectionObservation {
            now_ms: now,
            bar: Some(&report),
            best_ask: (!short).then_some(PriceEvidence {
                receipt: "entry-ask",
                ..mark
            }),
            best_bid: short.then_some(PriceEvidence {
                receipt: "entry-bid",
                ..mark
            }),
            mark: Some(mark),
            possible_liquidation: false,
            emergency_reduction: false,
        }))
        .unwrap();
    assert_eq!(report.action, Some(ProtectionAction::PrepareEntry));
    (protection, report)
}

fn gate_admit(
    limits: &mut futures_lab::LimitSession,
    ledger: &futures_lab::LedgerSession,
    protection: &futures_lab::ProtectionSession,
    report: &futures_lab::ProtectionReport,
) -> futures_lab::EntryDecision {
    use futures_lab::{
        BookEvidence, BookLevel, CostProfile, EvidenceKind, FundingBasis, FundingEstimate,
        FundingInterval, LotCostRequest, PriceEvidence, RiskSchedule, RiskTier, Stamp, TermVersion,
    };
    let now = report.decision_at_ms;
    let spec = market_spec();
    let mut terms = market_terms();
    terms
        .append_tier(TermVersion {
            revision: 1,
            effective_from_ms: START,
            effective_until_ms: START + DAY,
            available_at_ms: START,
            source_ref: "tier".into(),
            evidence: EvidenceKind::Scenario,
            value: RiskSchedule {
                tiers: vec![RiskTier {
                    id: 1,
                    symbol: "ETHUSDT".into(),
                    limit_notional: d("100000"),
                    maintenance_margin_percent: d("0.5"),
                    initial_margin_percent: d("2"),
                    lowest: true,
                    max_leverage: d("50"),
                    maintenance_margin_deduction: Decimal::ZERO,
                }],
            },
        })
        .unwrap();
    terms
        .append_interval(TermVersion {
            revision: 1,
            effective_from_ms: START,
            effective_until_ms: START + 8 * DAY,
            available_at_ms: START,
            source_ref: "interval".into(),
            evidence: EvidenceKind::Scenario,
            value: FundingInterval {
                minutes: 480,
                anchor_ms: 28_800_000,
            },
        })
        .unwrap();
    let stamp = Stamp {
        effective_at_ms: now,
        available_at_ms: now,
        raw_sha256: "c".repeat(64),
        receipt: "spec".into(),
    };
    let reference = report.reference_price.unwrap();
    let short = report.side == Some(futures_lab::PositionSide::Short);
    let bids = [BookLevel {
        price: if short {
            reference
        } else {
            reference - d("0.01")
        },
        quantity: d("10"),
    }];
    let asks = [BookLevel {
        price: if short {
            reference + d("0.01")
        } else {
            reference
        },
        quantity: d("10"),
    }];
    let estimate = FundingEstimate {
        symbol: "ETHUSDT".into(),
        settlement_ms: now.div_ceil(28_800_000) * 28_800_000,
        estimated_rate: d("0.0001"),
        available_at_ms: now,
        receipt: "funding".into(),
    };
    limits
        .admit_entry(
            ledger,
            protection,
            LotCostRequest {
                spec: &spec,
                spec_stamp: &stamp,
                terms: &terms,
                side: report.side.unwrap(),
                quantity: d("99"),
                reference_price: report.reference_price.unwrap(),
                stop_price: report.stop.unwrap(),
                mark: PriceEvidence {
                    symbol: "ETHUSDT",
                    price: report.mark_price.unwrap(),
                    effective_at_ms: report.mark_effective_at_ms.unwrap(),
                    available_at_ms: report.mark_available_at_ms.unwrap(),
                    receipt: report.mark_receipt.as_deref().unwrap(),
                },
                book: BookEvidence {
                    symbol: "ETHUSDT",
                    effective_at_ms: now,
                    available_at_ms: now,
                    receipt: "entry-book",
                    bids: &bids,
                    asks: &asks,
                },
                estimate: &estimate,
                funding_basis: FundingBasis::SpecificationBound,
                profile: CostProfile::Baseline,
                as_of_ms: now,
                max_quote_age_ms: 500,
                max_spec_age_ms: 500,
                max_funding_age_ms: 500,
            },
        )
        .unwrap()
}

#[test]
fn entry_candidate_is_consumed_across_restart_and_zero_fill_cancellation() {
    use futures_lab::{EntryDecision, EntryDenial, PositionGatePhase};
    let dir = tempdir().unwrap();
    let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    let signal = START + 3_600_000;
    let (protection, report) = gate_candidate(signal);
    let at = report.decision_at_ms;
    limits
        .observe_ledger(&ledger, "first", at, true, None)
        .unwrap();
    let EntryDecision::Admitted(intent) = gate_admit(&mut limits, &ledger, &protection, &report)
    else {
        panic!("no admission")
    };
    assert!(intent.quantity > Decimal::ZERO && intent.quantity < d("99"));
    assert_eq!(intent.epoch, 1);
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::EntryPending
    );
    let pin = limits.pin();
    assert_eq!(
        gate_admit(&mut limits, &ledger, &protection, &report),
        EntryDecision::Denied(EntryDenial::AlreadyConsumed)
    );
    assert_eq!(limits.pin(), pin);
    drop(limits);
    let mut limits = open_limits(&path, &pin).unwrap();
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::EntryPending
    );
    limits
        .finalize_entry(&ledger, &intent.intent_id, at + 1, true)
        .unwrap();
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::Flat
    );
    let (mut prior, earlier) = gate_candidate(signal - 3_600_000);
    prior
        .apply(futures_lab::ProtectionEvent::Reconcile(
            futures_lab::Reconciliation {
                signal_ms: earlier.signal_ms.unwrap(),
                action_id: earlier.action_id.unwrap(),
                kind: futures_lab::ReconciliationKind::Cancelled,
                effective_at_ms: earlier.decision_at_ms + 1,
                available_at_ms: earlier.decision_at_ms + 1,
                remaining: Decimal::ZERO,
            },
        ))
        .unwrap();
    let (replayed, same) = gate_candidate_with(signal, Some(prior));
    assert_ne!(same.action_id, report.action_id);
    limits
        .observe_ledger(&ledger, "resync", at + 1, true, None)
        .unwrap();
    assert_eq!(
        gate_admit(&mut limits, &ledger, &replayed, &same),
        EntryDecision::Denied(EntryDenial::AlreadyConsumed)
    );
    let (next, report) = gate_candidate(signal + 3_600_000);
    limits
        .observe_ledger(&ledger, "next", report.decision_at_ms, true, None)
        .unwrap();
    let EntryDecision::Admitted(second) = gate_admit(&mut limits, &ledger, &next, &report) else {
        panic!("next candidate denied")
    };
    assert_eq!(second.epoch, 1);
    assert_ne!(second.intent_id, intent.intent_id);
}

#[test]
fn entry_requires_current_valuation_and_partial_fill_must_be_sealed() {
    use futures_lab::{EntryDecision, EntryDenial, LedgerEvent, PositionGatePhase};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let (protection, mut report) = gate_candidate(START + 3_600_000);
    let at = report.decision_at_ms;
    limits
        .observe_ledger(&ledger, "old", at - 1, true, None)
        .unwrap();
    assert_eq!(
        gate_admit(&mut limits, &ledger, &protection, &report),
        EntryDecision::Denied(EntryDenial::FinancialNotReady)
    );
    limits
        .observe_ledger(&ledger, "current", at, true, None)
        .unwrap();
    let original_stop = report.stop;
    report.stop = Some(original_stop.unwrap() - d("0.01"));
    assert_eq!(
        gate_admit(&mut limits, &ledger, &protection, &report),
        EntryDecision::Denied(EntryDenial::CandidateMismatch)
    );
    assert!(limits.state().position_gate.is_none());
    report.stop = original_stop;
    let EntryDecision::Admitted(intent) = gate_admit(&mut limits, &ledger, &protection, &report)
    else {
        panic!("no admission")
    };
    let q = d("0.1");
    assert!(q < intent.quantity);
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            fill_id: "partial".into(),
            side: intent.candidate.side,
            quantity: q,
            price: d("10.1"),
            fee_rate: d("0.00055"),
            collateral: d("1.01"),
            close_reserve: d("0.01"),
            effective_at_ms: at + 1,
            available_at_ms: at + 1,
        })
        .unwrap();
    assert!(
        limits
            .finalize_entry(&ledger, &intent.intent_id, at + 1, true)
            .is_err()
    );
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::EntryPending
    );
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            available_at_ms: at + 2,
        })
        .unwrap();
    assert!(
        limits
            .finalize_entry(&ledger, &intent.intent_id, at + 2, false)
            .is_err()
    );
    limits
        .finalize_entry(&ledger, &intent.intent_id, at + 2, true)
        .unwrap();
    let state = limits.state().position_gate.as_ref().unwrap();
    assert_eq!(state.phase, PositionGatePhase::Open);
    assert_eq!(state.remaining, q);
    let pin = limits.pin();
    let ordinal = pin.rows;
    let ledger_pin = ledger.pin();
    drop(limits);
    drop(ledger);
    let mut limits = open_limits(&dir.path().join("limits.ndjson"), &pin).unwrap();
    let ledger =
        futures_lab::open_ledger(&dir.path().join("ledger.ndjson"), Some(&ledger_pin)).unwrap();
    assert_eq!(limits.state().position_gate.as_ref().unwrap().remaining, q);
    assert_eq!(
        limits
            .finalize_entry(&ledger, &intent.intent_id, at + 2, true)
            .unwrap(),
        futures_lab::LimitOutcome::Duplicate { ordinal }
    );
    assert_eq!(limits.pin(), pin);
    let (other, report) = gate_candidate(intent.candidate.signal_ms + 3_600_000);
    assert_eq!(
        gate_admit(&mut limits, &ledger, &other, &report),
        EntryDecision::Denied(EntryDenial::Exposure)
    );
}

#[test]
fn gate_reads_exact_v2_prefix_and_goal_does_not_change_intent() {
    use futures_lab::{EntryDecision, Error, LimitPin};
    let mut baseline = None;
    for target in ["5", "10"] {
        let dir = tempdir().unwrap();
        let goal = dir.path().join("goal.json");
        std::fs::write(
            &goal,
            format!(r#"{{"initial_rub":"10000","weekly_return_percent":"{target}","weeks":52}}"#),
        )
        .unwrap();
        let report = futures_lab::run(["goal".into(), goal.into_os_string()]).unwrap();
        let goal_json = serde_json::to_value(report).unwrap();
        assert_eq!(goal_json["weekly_return_percent"], target);
        let ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
        let path = dir.path().join("limits.ndjson");
        let v2 = include_bytes!("fixtures/limits-v2.ndjson");
        std::fs::write(&path, v2).unwrap();
        let pin = LimitPin {
            rows: 1,
            journal_sha256: "fd82165068fae6ab3aaa564cbe635f499913e102a163d800f4c5e3d34fe0037e"
                .into(),
        };
        let mut limits = open_limits(&path, &pin).unwrap();
        let (p, r) = gate_candidate(START + 3_600_000);
        limits
            .observe_ledger(&ledger, "resync", r.decision_at_ms, true, None)
            .unwrap();
        let EntryDecision::Admitted(intent) = gate_admit(&mut limits, &ledger, &p, &r) else {
            panic!("no admission")
        };
        assert_eq!(limits.entries()[0].row.version, 2);
        assert_eq!(limits.entries()[2].row.version, 3);
        assert_eq!(limits.state().high_water, d("100"));
        let checkpoint = limits.pin();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(v2));
        if let Some((prior, prior_pin, prior_bytes)) = &baseline {
            assert_eq!(prior, &intent);
            assert_eq!(prior_pin, &checkpoint);
            assert_eq!(prior_bytes, &bytes);
        } else {
            baseline = Some((intent, checkpoint.clone(), bytes));
        }
        let forged = limits.entries()[2].row.observation.clone();
        assert!(matches!(limits.apply(forged), Err(Error::InvalidLimits)));
        assert_eq!(limits.pin(), checkpoint);
        drop(limits);
        let reopened = open_limits(&path, &pin).unwrap();
        assert_eq!(reopened.pin(), checkpoint);
    }
}

#[test]
fn opening_reconciliation_rejects_wrong_intent_late_and_excess_fills() {
    use futures_lab::{EntryDecision, EntryDenial, LedgerEvent, PositionGatePhase};
    for variant in ["wrong-id", "at-deadline", "overfill"] {
        let dir = tempdir().unwrap();
        let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
        let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
        let (p, r) = gate_candidate(START + 3_600_000);
        limits
            .observe_ledger(&ledger, "first", r.decision_at_ms, true, None)
            .unwrap();
        let EntryDecision::Admitted(intent) = gate_admit(&mut limits, &ledger, &p, &r) else {
            panic!("no admission")
        };
        let effective = if variant == "at-deadline" {
            intent.candidate.deadline_ms
        } else {
            r.decision_at_ms + 1
        };
        let quantity = if variant == "overfill" {
            intent.quantity + d("0.1")
        } else {
            d("0.1")
        };
        let id = if variant == "wrong-id" {
            "wrong".to_owned()
        } else {
            intent.intent_id.clone()
        };
        ledger
            .apply(LedgerEvent::OpenFill {
                position_epoch: intent.epoch,
                intent_id: id.clone(),
                fill_id: "fill".into(),
                side: intent.candidate.side,
                quantity,
                price: d("10.1"),
                fee_rate: d("0.00055"),
                collateral: quantity * d("10.1"),
                close_reserve: d("0.01"),
                effective_at_ms: effective,
                available_at_ms: effective,
            })
            .unwrap();
        ledger
            .apply(LedgerEvent::FinishOpening {
                position_epoch: intent.epoch,
                intent_id: id,
                available_at_ms: effective + 1,
            })
            .unwrap();
        let pin = limits.pin();
        assert!(
            limits
                .finalize_entry(&ledger, &intent.intent_id, effective + 1, true)
                .is_err(),
            "{variant}"
        );
        assert_eq!(limits.pin(), pin);
        assert_eq!(
            limits.state().position_gate.as_ref().unwrap().phase,
            PositionGatePhase::EntryPending
        );
        let (next, r) = gate_candidate(intent.candidate.signal_ms + 3_600_000);
        assert_eq!(
            gate_admit(&mut limits, &ledger, &next, &r),
            EntryDecision::Denied(EntryDenial::Exposure)
        );
    }
}

#[test]
fn gate_requires_both_durable_journals_and_rejects_untracked_flat_history() {
    use futures_lab::{EntryDecision, EntryDenial, LedgerEvent, PositionSide};
    let dir = tempdir().unwrap();
    let ledger_path = dir.path().join("ledger.ndjson");
    let path = dir.path().join("limits.ndjson");
    let ledger = create_ledger(&ledger_path, spec()).unwrap();
    let mut limits = create_limits(&path, configuration()).unwrap();
    let (p, r) = gate_candidate(START + 3_600_000);
    let now = r.decision_at_ms;
    limits
        .observe_ledger(&ledger, "first", now, true, None)
        .unwrap();
    let pin = limits.pin();
    std::fs::rename(&path, dir.path().join("detached")).unwrap();
    assert_eq!(
        gate_admit(&mut limits, &ledger, &p, &r),
        EntryDecision::Denied(EntryDenial::FinancialNotReady)
    );
    assert_eq!(limits.pin(), pin);
    assert!(limits.state().position_gate.is_none());
    std::fs::rename(dir.path().join("detached"), &path).unwrap();
    drop(limits);
    let mut limits = open_limits(&path, &pin).unwrap();
    limits
        .observe_ledger(&ledger, "reconciled", now, true, None)
        .unwrap();
    std::fs::rename(&ledger_path, dir.path().join("ledger-detached")).unwrap();
    assert_eq!(
        gate_admit(&mut limits, &ledger, &p, &r),
        EntryDecision::Denied(EntryDenial::FinancialNotReady)
    );
    assert!(limits.state().position_gate.is_none());

    let mut ledger = create_ledger(&dir.path().join("untracked.ndjson"), spec()).unwrap();
    opened(&mut ledger, PositionSide::Long);
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: 1,
            intent_id: "unauthorized-close".into(),
            fill_id: "closed".into(),
            quantity: d("1"),
            price: d("10"),
            fee_rate: d("0.00055"),
            effective_at_ms: START + 4,
            available_at_ms: START + 4,
        })
        .unwrap();
    assert!(ledger.view().open_quantity.is_zero());
    let mut limits = create_limits(&dir.path().join("limits-new.ndjson"), configuration()).unwrap();
    limits
        .observe_ledger(&ledger, "new", now, true, None)
        .unwrap();
    assert!(limits.verified_financial_ready_at(&ledger, now));
    assert_eq!(
        gate_admit(&mut limits, &ledger, &p, &r),
        EntryDecision::Denied(EntryDenial::UntrackedLedger)
    );
    assert!(limits.state().position_gate.is_none());
}

#[test]
fn opening_reconciliation_accepts_late_known_cash_adjustments_without_addon() {
    use futures_lab::{EntryDecision, FundingMark, LedgerEvent, PositionGatePhase, SettledFunding};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let (p, r) = gate_candidate(START + 3_600_000);
    let at = r.decision_at_ms;
    limits
        .observe_ledger(&ledger, "first", at, true, None)
        .unwrap();
    let EntryDecision::Admitted(intent) = gate_admit(&mut limits, &ledger, &p, &r) else {
        panic!("no admission")
    };
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            fill_id: "partial".into(),
            side: intent.candidate.side,
            quantity: d("0.1"),
            price: d("10.1"),
            fee_rate: d("0.00055"),
            collateral: d("1.01"),
            close_reserve: d("0.01"),
            effective_at_ms: at + 1,
            available_at_ms: at + 1,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            available_at_ms: at + 2,
        })
        .unwrap();
    let settle = at + 10_000;
    ledger
        .apply(LedgerEvent::SettleFunding {
            position_epoch: intent.epoch,
            symbol: "ETHUSDT".into(),
            settled: SettledFunding {
                settlement_ms: settle,
                settled_rate: d("0.001"),
                available_at_ms: settle + 1,
                receipt: "funding-known".into(),
            },
            mark: FundingMark {
                price: d("10.1"),
                effective_at_ms: settle,
                available_at_ms: settle + 1,
                source_ref: "mark-known".into(),
            },
            fills_complete_through_ms: settle + 5000,
            available_at_ms: settle + 5001,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::CorrectFee {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            fill_id: "partial".into(),
            correction_id: "fee-correction".into(),
            expected_revision: 1,
            corrected_fee_rate: d("0.0006"),
            available_at_ms: settle + 5002,
        })
        .unwrap();
    limits
        .finalize_entry(&ledger, &intent.intent_id, settle + 5002, true)
        .unwrap();
    let gate = limits.state().position_gate.as_ref().unwrap();
    assert_eq!(gate.phase, PositionGatePhase::Open);
    assert_eq!(gate.remaining, d("0.1"));
    assert_eq!(gate.first_fill_ms, Some(at + 1));
    assert_eq!(gate.ledger_pin, ledger.pin());
    assert_eq!(ledger.view().funding_net, d("-0.00101"));
    assert_eq!(ledger.view().fees_paid, d("0.000606"));
}

fn gate_open(
    limits: &mut futures_lab::LimitSession,
    ledger: &mut futures_lab::LedgerSession,
) -> futures_lab::EntryIntent {
    use futures_lab::{EntryDecision, LedgerEvent};
    let (p, r) = gate_candidate(START + 3_600_000);
    let at = r.decision_at_ms;
    limits
        .observe_ledger(ledger, "first", at, true, None)
        .unwrap();
    let EntryDecision::Admitted(intent) = gate_admit(limits, ledger, &p, &r) else {
        panic!("no admission")
    };
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            fill_id: "all".into(),
            side: intent.candidate.side,
            quantity: intent.quantity,
            price: d("10.1"),
            fee_rate: d("0.00055"),
            collateral: intent.quantity * d("10.1"),
            close_reserve: d("0.01"),
            effective_at_ms: at + 1,
            available_at_ms: at + 1,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: intent.epoch,
            intent_id: intent.intent_id.clone(),
            available_at_ms: at + 2,
        })
        .unwrap();
    limits
        .finalize_entry(ledger, &intent.intent_id, at + 2, true)
        .unwrap();
    *intent
}

fn gate_mark(ledger: &mut futures_lab::LedgerSession, epoch: u64, now: u64, price: &str) {
    ledger
        .apply(futures_lab::LedgerEvent::Mark {
            position_epoch: epoch,
            mark_id: format!("mark-{now}"),
            price: d(price),
            effective_at_ms: now,
            available_at_ms: now,
        })
        .unwrap();
}

fn with_reduction_market<T>(
    now: u64,
    bid: &str,
    ask: &str,
    quantity: Decimal,
    run: impl FnOnce(futures_lab::ExitValuationMarket<'_>) -> T,
) -> T {
    use futures_lab::{BookEvidence, BookLevel, CostProfile, ExitValuationMarket, Stamp};
    let spec = market_spec();
    let mut terms = market_terms();
    terms
        .append_tier(futures_lab::TermVersion {
            revision: 1,
            effective_from_ms: START,
            effective_until_ms: START + 8 * DAY,
            available_at_ms: START,
            source_ref: "exit-tier".into(),
            evidence: futures_lab::EvidenceKind::Scenario,
            value: futures_lab::RiskSchedule {
                tiers: vec![futures_lab::RiskTier {
                    id: 1,
                    symbol: "ETHUSDT".into(),
                    limit_notional: d("100000"),
                    maintenance_margin_percent: d("0.5"),
                    initial_margin_percent: d("2"),
                    lowest: true,
                    max_leverage: d("50"),
                    maintenance_margin_deduction: Decimal::ZERO,
                }],
            },
        })
        .unwrap();
    let stamp = Stamp {
        effective_at_ms: now,
        available_at_ms: now,
        raw_sha256: "d".repeat(64),
        receipt: "exit-spec".into(),
    };
    let bids = [BookLevel {
        price: d(bid),
        quantity,
    }];
    let asks = [BookLevel {
        price: d(ask),
        quantity,
    }];
    let receipt = format!("exit-book-{now}");
    run(ExitValuationMarket {
        spec: &spec,
        stamp: &stamp,
        terms: &terms,
        profile: CostProfile::Baseline,
        book: BookEvidence {
            symbol: "ETHUSDT",
            effective_at_ms: now,
            available_at_ms: now,
            receipt: &receipt,
            bids: &bids,
            asks: &asks,
        },
    })
}

fn reduce_at(
    limits: &mut futures_lab::LimitSession,
    ledger: &futures_lab::LedgerSession,
    now: u64,
    quantity: Decimal,
) -> futures_lab::ReductionDecision {
    with_reduction_market(now, "10.09", "10.1", quantity, |market| {
        limits
            .request_reduction(ledger, now, Some(market), None)
            .unwrap()
    })
}

#[test]
fn halted_financial_state_permits_only_one_verified_reduction_and_retry() {
    use futures_lab::{
        LedgerEvent, PositionGatePhase, ReductionDecision, ReductionDenial, ReductionReason,
    };
    let dir = tempdir().unwrap();
    let ledger_path = dir.path().join("ledger.ndjson");
    let path = dir.path().join("limits.ndjson");
    let mut ledger = create_ledger(&ledger_path, spec()).unwrap();
    let mut limits = create_limits(&path, configuration()).unwrap();
    let opened = gate_open(&mut limits, &mut ledger);
    let q = opened.quantity;
    let at = opened.candidate.decision_ms + 3;
    gate_mark(&mut ledger, opened.epoch, at, "100");
    with_reduction_market(at, "99.99", "100", q, |m| {
        limits
            .observe_ledger(&ledger, "peak", at, true, Some(m))
            .unwrap();
    });
    let peak = limits.state().high_water;
    let at = at + 1;
    gate_mark(&mut ledger, opened.epoch, at, "10.1");
    with_reduction_market(at, "10.09", "10.1", q, |m| {
        limits
            .observe_ledger(&ledger, "drawdown", at, true, Some(m))
            .unwrap();
    });
    assert!(limits.state().halt_reasons.contains(&LimitHalt::Drawdown));
    assert!(!limits.verified_financial_ready_at(&ledger, at));
    // Full valuation unavailable, but the independent book permits one step of reduction.
    let at = at + 1;
    with_reduction_market(at, "10.09", "10.1", d("0.1"), |m| {
        limits
            .observe_ledger(&ledger, "shallow", at, true, Some(m))
            .unwrap();
    });
    assert_eq!(limits.state().current_equity, None);
    let ReductionDecision::Admitted(first) = reduce_at(&mut limits, &ledger, at, d("0.1")) else {
        panic!("no reduction")
    };
    assert_eq!(first.quantity, d("0.1"));
    assert!(first.reasons.contains(&ReductionReason::FinancialLimit));
    assert!(first.reduce_only);
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::ExitPending
    );
    let pin = limits.pin();
    assert!(matches!(
        reduce_at(&mut limits, &ledger, at, d("1")),
        ReductionDecision::Waiting {
            reason: ReductionDenial::Pending,
            ..
        }
    ));
    assert_eq!(limits.pin(), pin);
    drop(limits);
    let mut limits = open_limits(&path, &pin).unwrap();
    assert!(matches!(
        reduce_at(&mut limits, &ledger, at + 1, d("1")),
        ReductionDecision::Waiting {
            reason: ReductionDenial::Pending,
            ..
        }
    ));
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: opened.epoch,
            intent_id: first.intent_id.clone(),
            fill_id: "partial".into(),
            quantity: d("0.1"),
            price: d("10.09"),
            fee_rate: d("0.00055"),
            effective_at_ms: at + 1,
            available_at_ms: at + 1,
        })
        .unwrap();
    gate_mark(
        &mut ledger,
        opened.epoch,
        at + 1,
        &opened.candidate.stop.to_string(),
    );
    assert!(matches!(
        reduce_at(&mut limits, &ledger, at + 1, q),
        ReductionDecision::Waiting {
            reason: ReductionDenial::Pending,
            ..
        }
    ));
    assert!(
        limits
            .state()
            .position_gate
            .as_ref()
            .unwrap()
            .reduction
            .as_ref()
            .unwrap()
            .reasons
            .contains(&ReductionReason::Stop)
    );
    assert!(
        limits
            .finalize_reduction(&ledger, &first.intent_id, at + 1, false)
            .is_err()
    );
    limits
        .finalize_reduction(&ledger, &first.intent_id, at + 1, true)
        .unwrap();
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().remaining,
        q - d("0.1")
    );
    let pin = limits.pin();
    assert_eq!(
        limits
            .finalize_reduction(&ledger, &first.intent_id, at + 1, true)
            .unwrap(),
        futures_lab::LimitOutcome::Duplicate { ordinal: pin.rows }
    );
    let ReductionDecision::Admitted(second) = reduce_at(&mut limits, &ledger, at + 2, q) else {
        panic!("no retry")
    };
    assert_ne!(second.intent_id, first.intent_id);
    assert_eq!(second.quantity, q - d("0.1"));
    limits
        .finalize_reduction(&ledger, &second.intent_id, at + 3, true)
        .unwrap();
    assert!(matches!(
        with_reduction_market(at + 2, "10.09", "10.1", q, |market| limits
            .request_reduction(&ledger, at + 3, Some(market), None)
            .unwrap()),
        ReductionDecision::Waiting {
            reason: ReductionDenial::AwaitFreshQuote,
            ..
        }
    ));
    let ReductionDecision::Admitted(third) = reduce_at(&mut limits, &ledger, at + 4, q) else {
        panic!("no retry")
    };
    limits
        .finalize_reduction(&ledger, &third.intent_id, at + 5, true)
        .unwrap();
    let state = limits
        .state()
        .position_gate
        .as_ref()
        .unwrap()
        .reduction
        .as_ref()
        .unwrap();
    assert!(state.alert_latched);
    assert_eq!(state.consecutive_no_fill, 2);
    let ReductionDecision::Admitted(last) = reduce_at(&mut limits, &ledger, at + 6, q) else {
        panic!("no final")
    };
    ledger
        .apply(LedgerEvent::CloseFill {
            position_epoch: opened.epoch,
            intent_id: last.intent_id.clone(),
            fill_id: "rest".into(),
            quantity: last.quantity,
            price: d("10.09"),
            fee_rate: d("0.00055"),
            effective_at_ms: at + 7,
            available_at_ms: at + 7,
        })
        .unwrap();
    limits
        .finalize_reduction(&ledger, &last.intent_id, at + 7, true)
        .unwrap();
    assert_eq!(
        limits.state().position_gate.as_ref().unwrap().phase,
        PositionGatePhase::Flat
    );
    assert_eq!(limits.state().high_water, peak);
    assert!(limits.state().halt_reasons.contains(&LimitHalt::Drawdown));
    assert!(ledger.view().open_quantity.is_zero());
}

#[test]
fn crossed_stop_is_latched_without_quote_and_survives_restart() {
    use futures_lab::{ReductionDecision, ReductionDenial, ReductionReason};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    let opened = gate_open(&mut limits, &mut ledger);
    let now = opened.candidate.decision_ms + 3;
    gate_mark(
        &mut ledger,
        opened.epoch,
        now,
        &opened.candidate.stop.to_string(),
    );
    let result = limits.request_reduction(&ledger, now, None, None).unwrap();
    assert!(matches!(
        result,
        ReductionDecision::Waiting {
            reason: ReductionDenial::QuoteUnavailable,
            ..
        }
    ));
    assert!(
        limits
            .state()
            .position_gate
            .as_ref()
            .unwrap()
            .reduction
            .as_ref()
            .unwrap()
            .reasons
            .contains(&ReductionReason::Stop)
    );
    let pin = limits.pin();
    drop(limits);
    let mut limits = open_limits(&path, &pin).unwrap();
    gate_mark(&mut ledger, opened.epoch, now + 1, "10.2");
    let ReductionDecision::Admitted(intent) =
        reduce_at(&mut limits, &ledger, now + 1, opened.quantity)
    else {
        panic!("lost stop")
    };
    assert!(intent.reasons.contains(&ReductionReason::Stop));
    assert_eq!(intent.quantity, opened.quantity);
}

#[test]
fn v3_prefix_and_goal_invariance_survive_protective_exit_and_new_epoch() {
    use futures_lab::{EntryDecision, LedgerEvent, LimitPin, ReductionDecision, ReductionReason};
    let mut baseline = None;
    for target in ["5", "10"] {
        let dir = tempdir().unwrap();
        let goal = dir.path().join("goal.json");
        std::fs::write(
            &goal,
            format!(r#"{{"initial_rub":"10000","weekly_return_percent":"{target}","weeks":52}}"#),
        )
        .unwrap();
        let report = futures_lab::run(["goal".into(), goal.into_os_string()]).unwrap();
        assert_eq!(
            serde_json::to_value(report).unwrap()["weekly_return_percent"],
            target
        );
        let path = dir.path().join("limits.ndjson");
        let v3 = include_bytes!("fixtures/limits-v3.ndjson");
        std::fs::write(&path, v3).unwrap();
        let pin = LimitPin {
            rows: 3,
            journal_sha256: "52b2a46a3ff1ba9e290bd5c2f6589d94fb5ea76faaf9b58631667a24ade2d1d3"
                .into(),
        };
        let ledger_path = dir.path().join("ledger.ndjson");
        std::fs::write(
            &ledger_path,
            include_bytes!("fixtures/ledger-v3-open.ndjson"),
        )
        .unwrap();
        let ledger_pin = LedgerPin {
            rows: 2,
            journal_sha256: "a462cd7131f0609b4cd833622901c694272641e7dbe13cd4b9fcd1fd881f9919"
                .into(),
        };
        let mut ledger = futures_lab::open_ledger(&ledger_path, Some(&ledger_pin)).unwrap();
        let mut limits = open_limits(&path, &pin).unwrap();
        let opening = limits.state().position_gate.as_ref().unwrap().entry.clone();
        let now = opening.candidate.decision_ms + 3;
        gate_mark(
            &mut ledger,
            opening.epoch,
            now,
            &opening.candidate.stop.to_string(),
        );
        let ReductionDecision::Admitted(exit) =
            reduce_at(&mut limits, &ledger, now, opening.quantity)
        else {
            panic!("no exit")
        };
        assert!(exit.reasons.contains(&ReductionReason::Stop));
        assert_eq!(limits.entries()[2].row.version, 3);
        assert_eq!(limits.entries()[3].row.version, 4);
        ledger
            .apply(LedgerEvent::CloseFill {
                position_epoch: opening.epoch,
                intent_id: exit.intent_id.clone(),
                fill_id: "exit".into(),
                quantity: exit.quantity,
                price: d("10.09"),
                fee_rate: d("0.00055"),
                effective_at_ms: now + 1,
                available_at_ms: now + 1,
            })
            .unwrap();
        limits
            .finalize_reduction(&ledger, &exit.intent_id, now + 1, true)
            .unwrap();
        let checkpoint = limits.pin();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(v3));
        if let Some((prior, prior_pin, prior_bytes)) = &baseline {
            assert_eq!(prior, &exit);
            assert_eq!(prior_pin, &checkpoint);
            assert_eq!(prior_bytes, &bytes);
        } else {
            baseline = Some((exit, checkpoint.clone(), bytes));
        }
        drop(limits);
        let mut limits = open_limits(&path, &pin).unwrap();
        assert_eq!(limits.pin(), checkpoint);
        let (p, r) = gate_candidate(opening.candidate.signal_ms + 3_600_000);
        limits
            .observe_ledger(&ledger, "flat-reconciled", r.decision_at_ms, true, None)
            .unwrap();
        let EntryDecision::Admitted(next) = gate_admit(&mut limits, &ledger, &p, &r) else {
            panic!("new epoch denied")
        };
        assert_eq!(next.epoch, opening.epoch + 1);
        assert!(
            limits
                .state()
                .position_gate
                .as_ref()
                .unwrap()
                .reduction
                .is_none()
        );
        assert_eq!(limits.entries().last().unwrap().row.version, 4);
    }
}

#[test]
fn holding_limit_is_inclusive_and_missing_mark_does_not_fake_a_close() {
    use futures_lab::{ReductionDecision, ReductionDenial, ReductionReason};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let entry = gate_open(&mut limits, &mut ledger);
    let elapsed = entry.candidate.decision_ms + 1 + 168 * 3_600_000;
    assert!(matches!(
        limits
            .request_reduction(&ledger, elapsed - 1, None, None)
            .unwrap(),
        ReductionDecision::Waiting {
            reason: ReductionDenial::NoTrigger,
            ..
        }
    ));
    assert!(matches!(
        limits
            .request_reduction(&ledger, elapsed, None, None)
            .unwrap(),
        ReductionDecision::Waiting {
            reason: ReductionDenial::QuoteUnavailable,
            ..
        }
    ));
    assert!(ledger.view().mark.is_none());
    assert_eq!(ledger.view().open_quantity, entry.quantity);
    let ReductionDecision::Admitted(intent) =
        reduce_at(&mut limits, &ledger, elapsed + 1, entry.quantity)
    else {
        panic!("holding exit missing")
    };
    assert_eq!(intent.reasons, vec![ReductionReason::HoldingLimit]);
}

#[test]
fn reduction_rejects_wrong_id_excess_price_and_unknown_residual() {
    use futures_lab::{LedgerEvent, PositionGatePhase, ReductionDecision, ReductionDenial};
    for variant in ["wrong-id", "excess", "outside-limit"] {
        let dir = tempdir().unwrap();
        let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
        let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
        let opened = gate_open(&mut limits, &mut ledger);
        let now = opened.candidate.decision_ms + 3;
        gate_mark(
            &mut ledger,
            opened.epoch,
            now,
            &opened.candidate.stop.to_string(),
        );
        let ReductionDecision::Admitted(exit) = reduce_at(&mut limits, &ledger, now, d("0.1"))
        else {
            panic!("no exit")
        };
        let id = if variant == "wrong-id" {
            "wrong".into()
        } else {
            exit.intent_id.clone()
        };
        let q = if variant == "excess" {
            d("0.2")
        } else {
            d("0.1")
        };
        let price = if variant == "outside-limit" {
            d("9")
        } else {
            d("10.09")
        };
        ledger
            .apply(LedgerEvent::CloseFill {
                position_epoch: opened.epoch,
                intent_id: id,
                fill_id: "unverified".into(),
                quantity: q,
                price,
                fee_rate: d("0.00055"),
                effective_at_ms: now + 1,
                available_at_ms: now + 1,
            })
            .unwrap();
        let pin = limits.pin();
        assert!(
            limits
                .finalize_reduction(&ledger, &exit.intent_id, now + 1, true)
                .is_err(),
            "{variant}"
        );
        assert_eq!(limits.pin(), pin);
        assert_eq!(
            limits.state().position_gate.as_ref().unwrap().phase,
            PositionGatePhase::ExitPending
        );
        assert!(matches!(
            reduce_at(&mut limits, &ledger, now + 2, d("1")),
            ReductionDecision::Waiting {
                reason: ReductionDenial::Pending,
                ..
            }
        ));
    }
}

#[test]
fn modeled_liquidation_has_priority_and_halts_version_even_without_usable_book() {
    use futures_lab::{
        EntryDecision, LedgerEvent, ReductionDecision, ReductionDenial, ReductionReason,
    };
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let (p, r) = gate_candidate_side(START + 3_600_000, None, true);
    let at = r.decision_at_ms;
    limits
        .observe_ledger(&ledger, "first", at, true, None)
        .unwrap();
    let EntryDecision::Admitted(entry) = gate_admit(&mut limits, &ledger, &p, &r) else {
        panic!("short size not admitted")
    };
    let price = entry.candidate.reference;
    ledger
        .apply(LedgerEvent::OpenFill {
            position_epoch: entry.epoch,
            intent_id: entry.intent_id.clone(),
            fill_id: "short".into(),
            side: entry.candidate.side,
            quantity: entry.quantity,
            price,
            fee_rate: d("0.00055"),
            collateral: entry.quantity * price,
            close_reserve: entry.close_reserve,
            effective_at_ms: at + 1,
            available_at_ms: at + 1,
        })
        .unwrap();
    ledger
        .apply(LedgerEvent::FinishOpening {
            position_epoch: entry.epoch,
            intent_id: entry.intent_id.clone(),
            available_at_ms: at + 2,
        })
        .unwrap();
    limits
        .finalize_entry(&ledger, &entry.intent_id, at + 2, true)
        .unwrap();
    let now = at + 3;
    gate_mark(&mut ledger, entry.epoch, now, "30");
    let result = with_reduction_market(now, "29.99", "30", entry.quantity, |mut m| {
        m.book.bids = &[];
        limits
            .request_reduction(&ledger, now, Some(m), None)
            .unwrap()
    });
    assert!(matches!(
        result,
        ReductionDecision::Waiting {
            reason: ReductionDenial::QuoteUnavailable,
            ..
        }
    ));
    assert!(
        limits
            .state()
            .halt_reasons
            .contains(&LimitHalt::ModeledLiquidation)
    );
    assert_eq!(
        limits
            .state()
            .position_gate
            .as_ref()
            .unwrap()
            .reduction
            .as_ref()
            .unwrap()
            .reasons[0],
        ReductionReason::Liquidation
    );
    let result = with_reduction_market(now + 1, "29.99", "30", entry.quantity, |m| {
        limits
            .request_reduction(&ledger, now + 1, Some(m), None)
            .unwrap()
    });
    let ReductionDecision::Admitted(exit) = result else {
        panic!("no protective buy")
    };
    assert_eq!(exit.reasons[0], ReductionReason::Liquidation);
    assert_eq!(exit.side, futures_lab::PositionSide::Short);
    assert!(exit.scenario_price >= exit.best_price && exit.scenario_price <= exit.limit_price);
}

#[test]
fn channel_equality_does_not_reduce_strict_break_and_conflict_do() {
    use futures_lab::{
        Candle, CandleInterval, CandleKind, CandleValues, DatasetAvailability, ReductionDecision,
        ReductionDenial, ReductionReason, TrendExposure, TrendInput, create_trend,
    };
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let entry = gate_open(&mut limits, &mut ledger);
    let mut trend = create_trend("ETHUSDT", DatasetAvailability::SyntheticFixture).unwrap();
    let hour = 3_600_000;
    let start = entry.candidate.signal_ms + hour;
    let make_bar = |i: u64, low: &str, close: &str| {
        let start_ms = start + i * hour;
        Candle {
            start_ms,
            effective_at_ms: start_ms + hour,
            available_at_ms: start_ms + hour + 100,
            values: CandleValues {
                open: d(close),
                high: d("10.2"),
                low: d(low),
                close: d(close),
                volume_base: Some(d("1")),
                turnover_quote: Some(d("10")),
            },
            receipt: format!("exit-bar-{i}"),
        }
    };
    for i in 0..11 {
        let c = make_bar(i, "9.9", if i == 10 { "9.9" } else { "10" });
        let report = trend
            .observe(TrendInput {
                symbol: "ETHUSDT",
                kind: CandleKind::Contract,
                interval: CandleInterval::Hour,
                finalized: true,
                candle: &c,
                decision_at_ms: c.available_at_ms,
                exposure: TrendExposure::Position,
            })
            .unwrap();
        if i == 10 {
            assert_eq!(report.exit_channel_low, Some(d("9.9")));
            assert!(matches!(
                limits
                    .request_reduction(&ledger, c.available_at_ms, None, Some(&trend))
                    .unwrap(),
                ReductionDecision::Waiting {
                    reason: ReductionDenial::NoTrigger,
                    ..
                }
            ));
        }
    }
    let c = make_bar(11, "9.8", "9.8");
    trend
        .observe(TrendInput {
            symbol: "ETHUSDT",
            kind: CandleKind::Contract,
            interval: CandleInterval::Hour,
            finalized: true,
            candle: &c,
            decision_at_ms: c.available_at_ms,
            exposure: TrendExposure::Position,
        })
        .unwrap();
    assert!(matches!(
        limits
            .request_reduction(&ledger, c.available_at_ms, None, Some(&trend))
            .unwrap(),
        ReductionDecision::Waiting {
            reason: ReductionDenial::QuoteUnavailable,
            ..
        }
    ));
    let ReductionDecision::Admitted(exit) =
        reduce_at(&mut limits, &ledger, c.available_at_ms + 1, entry.quantity)
    else {
        panic!("no channel exit")
    };
    assert_eq!(exit.reasons, vec![ReductionReason::Channel]);
    let changed = make_bar(11, "9.7", "9.7");
    trend
        .observe(TrendInput {
            symbol: "ETHUSDT",
            kind: CandleKind::Contract,
            interval: CandleInterval::Hour,
            finalized: true,
            candle: &changed,
            decision_at_ms: c.available_at_ms + 2,
            exposure: TrendExposure::Position,
        })
        .unwrap();
    assert!(matches!(
        limits
            .request_reduction(&ledger, c.available_at_ms + 2, None, Some(&trend))
            .unwrap(),
        ReductionDecision::Waiting {
            reason: ReductionDenial::Pending,
            ..
        }
    ));
    assert!(
        limits
            .state()
            .halt_reasons
            .contains(&LimitHalt::TrendConflict)
    );
    let state = limits
        .state()
        .position_gate
        .as_ref()
        .unwrap()
        .reduction
        .as_ref()
        .unwrap();
    assert!(state.reasons.contains(&ReductionReason::Emergency));
    assert_eq!(
        state.last_attempt.as_ref().unwrap().intent_id,
        exit.intent_id
    );
}

#[test]
fn stale_mark_is_not_a_stop_and_detached_ledger_never_reduces() {
    use futures_lab::{ReductionDecision, ReductionDenial};
    let dir = tempdir().unwrap();
    let ledger_path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&ledger_path, spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let entry = gate_open(&mut limits, &mut ledger);
    let now = entry.candidate.decision_ms + 3;
    gate_mark(
        &mut ledger,
        entry.epoch,
        now,
        &entry.candidate.stop.to_string(),
    );
    assert!(matches!(
        reduce_at(&mut limits, &ledger, now + 501, entry.quantity),
        ReductionDecision::Waiting {
            reason: ReductionDenial::NoTrigger,
            ..
        }
    ));
    gate_mark(
        &mut ledger,
        entry.epoch,
        now + 502,
        &entry.candidate.stop.to_string(),
    );
    let result = with_reduction_market(now, "10.09", "10.1", entry.quantity, |market| {
        limits
            .request_reduction(&ledger, now + 502, Some(market), None)
            .unwrap()
    });
    assert!(matches!(
        result,
        ReductionDecision::Waiting {
            reason: ReductionDenial::QuoteUnavailable,
            ..
        }
    ));
    let pin = limits.pin();
    std::fs::rename(ledger_path, dir.path().join("gone")).unwrap();
    assert!(matches!(
        reduce_at(&mut limits, &ledger, now + 503, entry.quantity),
        ReductionDecision::Waiting {
            reason: ReductionDenial::UntrackedLedger,
            ..
        }
    ));
    assert_eq!(limits.pin(), pin);
}

#[test]
fn daily_limit_without_drawdown_still_enables_protection() {
    use futures_lab::{ReductionDecision, ReductionReason};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut limits = create_limits(&dir.path().join("limits.ndjson"), configuration()).unwrap();
    let entry = gate_open(&mut limits, &mut ledger);
    let at = entry.candidate.decision_ms + 3;
    let bid = (entry.candidate.reference - d("1.1") / entry.quantity).round_dp(2);
    let ask = bid + d("0.01");
    assert!(bid > d("0.01"));
    gate_mark(&mut ledger, entry.epoch, at, &bid.to_string());
    with_reduction_market(
        at,
        &bid.to_string(),
        &ask.to_string(),
        entry.quantity,
        |market| {
            limits
                .observe_ledger(&ledger, "day-loss", at, true, Some(market))
                .unwrap();
        },
    );
    assert!(limits.state().day.loss_latched);
    assert!(!limits.state().week.loss_latched);
    assert!(limits.state().halt_reasons.is_empty());
    assert!(!limits.verified_financial_ready_at(&ledger, at));
    let ReductionDecision::Admitted(exit) = with_reduction_market(
        at,
        &bid.to_string(),
        &ask.to_string(),
        entry.quantity,
        |market| {
            limits
                .request_reduction(&ledger, at, Some(market), None)
                .unwrap()
        },
    ) else {
        panic!("daily lock prevented protection")
    };
    assert!(exit.reasons.contains(&ReductionReason::FinancialLimit));
}

#[test]
fn unavailable_risk_storage_preserves_reason_and_does_not_confirm_reduction() {
    use futures_lab::{ReductionDecision, ReductionDenial, ReductionReason};
    let dir = tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let path = dir.path().join("limits.ndjson");
    let mut limits = create_limits(&path, configuration()).unwrap();
    let entry = gate_open(&mut limits, &mut ledger);
    let at = entry.candidate.decision_ms + 3;
    gate_mark(
        &mut ledger,
        entry.epoch,
        at,
        &entry.candidate.stop.to_string(),
    );
    limits.request_reduction(&ledger, at, None, None).unwrap();
    let pin = limits.pin();
    std::fs::rename(&path, dir.path().join("gone")).unwrap();
    let result = reduce_at(&mut limits, &ledger, at + 1, entry.quantity);
    assert_eq!(
        result,
        ReductionDecision::Waiting {
            reason: ReductionDenial::StorageUnavailable,
            reasons: vec![ReductionReason::Stop]
        }
    );
    assert_eq!(limits.pin(), pin);
    assert_eq!(ledger.view().open_quantity, entry.quantity);
    let mut untracked =
        create_limits(&dir.path().join("untracked.ndjson"), configuration()).unwrap();
    assert!(matches!(
        reduce_at(&mut untracked, &ledger, at + 1, entry.quantity),
        ReductionDecision::Waiting {
            reason: ReductionDenial::UntrackedLedger,
            ..
        }
    ));
}
