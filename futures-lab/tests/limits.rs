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
