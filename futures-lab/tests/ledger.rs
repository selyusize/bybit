use futures_lab::{LedgerEvent, LedgerSpec, PositionSide, create_ledger};
use rust_decimal::Decimal;
use std::str::FromStr;

fn d(value: &str) -> Decimal {
    Decimal::from_str(value).unwrap()
}

fn spec() -> LedgerSpec {
    LedgerSpec {
        run_id: "run-1".into(),
        account_id: "virtual-1".into(),
        symbol: "BTCUSDT".into(),
        initial_balance: d("100"),
    }
}

fn open(side: PositionSide) -> LedgerEvent {
    LedgerEvent::OpenFill {
        position_epoch: 1,
        intent_id: "entry-1".into(),
        fill_id: "fill-1".into(),
        side,
        quantity: d("0.01"),
        price: d("2000"),
        fee_rate: d("0.00055"),
        collateral: d("20"),
        close_reserve: d("0.02"),
        effective_at_ms: 100,
        available_at_ms: 101,
    }
}

fn finish() -> LedgerEvent {
    LedgerEvent::FinishOpening {
        position_epoch: 1,
        intent_id: "entry-1".into(),
        available_at_ms: 102,
    }
}

fn close(id: &str, quantity: &str, at: u64) -> LedgerEvent {
    LedgerEvent::CloseFill {
        position_epoch: 1,
        intent_id: "exit-1".into(),
        fill_id: id.into(),
        quantity: d(quantity),
        price: d("2100"),
        fee_rate: d("0.00055"),
        effective_at_ms: at,
        available_at_ms: at + 1,
    }
}

#[test]
fn partial_close_preserves_balance() {
    let dir = tempfile::tempdir().unwrap();
    let mut full = create_ledger(&dir.path().join("full.ndjson"), spec()).unwrap();
    let mut partial = create_ledger(&dir.path().join("partial.ndjson"), spec()).unwrap();
    for ledger in [&mut full, &mut partial] {
        ledger.apply(open(PositionSide::Long)).unwrap();
        ledger.apply(finish()).unwrap();
    }
    full.apply(close("all", "0.01", 120)).unwrap();
    partial.apply(close("first", "0.004", 120)).unwrap();
    let before = partial.view().clone();
    assert_eq!(before.open_quantity, d("0.006"));
    assert_eq!(before.collateral, d("12"));
    partial.apply(close("first", "0.004", 120)).unwrap();
    assert_eq!(partial.view(), &before);
    partial.apply(close("second", "0.006", 130)).unwrap();
    assert_eq!(full.view(), partial.view());
    assert_eq!(full.view().wallet_balance, d("100.97745"));
    assert_eq!(full.view().realized_pnl, d("1"));
    assert_eq!(full.view().fees_paid, d("0.02255"));
    assert_eq!(full.view().collateral, Decimal::ZERO);
    assert_eq!(full.view().close_reserve, Decimal::ZERO);
}

#[test]
fn short_accounting_and_mark_do_not_post_cash() {
    use futures_lab::LedgerOutcome;
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("short.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Short)).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("99.989"));
    assert_eq!(ledger.view().collateral, d("20"));
    assert_eq!(ledger.view().free_balance, d("79.969"));
    assert_eq!(ledger.view().unrealized_pnl, None);
    ledger.apply(finish()).unwrap();
    let mark = LedgerEvent::Mark {
        position_epoch: 1,
        mark_id: "mark-1".into(),
        price: d("2050"),
        effective_at_ms: 110,
        available_at_ms: 111,
    };
    ledger.apply(mark.clone()).unwrap();
    assert_eq!(ledger.view().unrealized_pnl, Some(d("-0.5")));
    assert_eq!(ledger.view().mark_equity, Some(d("99.489")));
    assert_eq!(ledger.view().wallet_balance, d("99.989"));
    assert_eq!(
        ledger.entries().last().unwrap().row.cash_delta,
        Decimal::ZERO
    );
    let pin = ledger.pin();
    assert_eq!(
        ledger.apply(mark).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 3 }
    );
    assert_eq!(ledger.pin(), pin);
    ledger.apply(close("all", "0.01", 120)).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("98.97745"));
    assert_eq!(ledger.view().realized_pnl, d("-1"));
    assert_eq!(ledger.view().fees_paid, d("0.02255"));
    assert_eq!(ledger.view().unrealized_pnl, Some(Decimal::ZERO));
    assert_eq!(ledger.view().mark_equity, Some(d("98.97745")));
    assert_eq!(ledger.view().free_balance, d("98.97745"));
}

#[test]
fn weighted_basis_nonterminating_allocation_matches_full_close() {
    let dir = tempfile::tempdir().unwrap();
    let mut large = spec();
    large.initial_balance = d("1000");
    let mut all = create_ledger(&dir.path().join("all.ndjson"), large.clone()).unwrap();
    let mut split = create_ledger(&dir.path().join("split.ndjson"), large).unwrap();
    for ledger in [&mut all, &mut split] {
        ledger
            .apply(LedgerEvent::OpenFill {
                position_epoch: 1,
                intent_id: "entry-1".into(),
                fill_id: "one".into(),
                side: PositionSide::Long,
                quantity: d("1"),
                price: d("100"),
                fee_rate: d("0.00055"),
                collateral: d("10"),
                close_reserve: d("0.01"),
                effective_at_ms: 100,
                available_at_ms: 101,
            })
            .unwrap();
        ledger
            .apply(LedgerEvent::OpenFill {
                position_epoch: 1,
                intent_id: "entry-1".into(),
                fill_id: "two".into(),
                side: PositionSide::Long,
                quantity: d("2"),
                price: d("101"),
                fee_rate: d("0.00055"),
                collateral: d("20"),
                close_reserve: d("0.02"),
                effective_at_ms: 101,
                available_at_ms: 102,
            })
            .unwrap();
        ledger.apply(finish()).unwrap();
        assert_eq!(ledger.view().open_entry_notional, d("302"));
        assert_eq!(ledger.view().open_quantity, d("3"));
    }
    let at105 = |id: &str, qty: &str, at| LedgerEvent::CloseFill {
        position_epoch: 1,
        intent_id: "exit-1".into(),
        fill_id: id.into(),
        quantity: d(qty),
        price: d("105"),
        fee_rate: d("0.00055"),
        effective_at_ms: at,
        available_at_ms: at + 1,
    };
    all.apply(at105("all", "3", 120)).unwrap();
    split.apply(at105("first", "1", 120)).unwrap();
    assert_eq!(
        split.view().open_entry_notional,
        d("201.333333333333333334")
    );
    assert_eq!(split.view().realized_pnl, d("4.333333333333333334"));
    split.apply(at105("second", "1", 130)).unwrap();
    split.apply(at105("third", "1", 140)).unwrap();
    assert_eq!(all.view(), split.view());
    assert_eq!(all.view().realized_pnl, d("13"));
    assert_eq!(all.view().fees_paid, d("0.33935"));
    assert_eq!(all.view().wallet_balance, d("1012.66065"));
}

#[test]
fn no_additions_reversal_overclose_or_unfunded_open_and_rejections_are_atomic() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    let genesis = ledger.pin();
    let mut huge = open(PositionSide::Long);
    if let LedgerEvent::OpenFill { collateral, .. } = &mut huge {
        *collateral = d("100");
    }
    assert!(matches!(ledger.apply(huge), Err(Error::LedgerFunds)));
    assert_eq!(ledger.pin(), genesis);
    ledger.apply(open(PositionSide::Long)).unwrap();
    let prefix = std::fs::read(&path).unwrap();
    let pin = ledger.pin();
    let mut reversed = open(PositionSide::Short);
    if let LedgerEvent::OpenFill { fill_id, .. } = &mut reversed {
        *fill_id = "new".into();
    }
    assert!(matches!(ledger.apply(reversed), Err(Error::LedgerPosition)));
    assert!(matches!(
        ledger.apply(close("premature", "0.01", 120)),
        Err(Error::LedgerPosition)
    ));
    assert_eq!(ledger.pin(), pin);
    assert_eq!(std::fs::read(&path).unwrap(), prefix);
    ledger.apply(finish()).unwrap();
    let mut add = open(PositionSide::Long);
    if let LedgerEvent::OpenFill {
        fill_id,
        effective_at_ms,
        available_at_ms,
        ..
    } = &mut add
    {
        *fill_id = "new".into();
        *effective_at_ms = 105;
        *available_at_ms = 106;
    }
    assert!(matches!(ledger.apply(add), Err(Error::LedgerPosition)));
    assert!(matches!(
        ledger.apply(close("over", "0.02", 110)),
        Err(Error::LedgerPosition)
    ));
    ledger.apply(close("all", "0.01", 120)).unwrap();
    let completed = ledger.pin();
    let mut stale = open(PositionSide::Long);
    if let LedgerEvent::OpenFill {
        position_epoch,
        fill_id,
        intent_id,
        effective_at_ms,
        available_at_ms,
        ..
    } = &mut stale
    {
        *position_epoch = 2;
        *intent_id = "entry-2".into();
        *fill_id = "new".into();
        *effective_at_ms = 119;
        *available_at_ms = 140;
    }
    assert!(matches!(ledger.apply(stale), Err(Error::LedgerClock)));
    assert_eq!(ledger.pin(), completed);
    let mut next = open(PositionSide::Long);
    if let LedgerEvent::OpenFill {
        position_epoch,
        intent_id,
        effective_at_ms,
        available_at_ms,
        ..
    } = &mut next
    {
        *position_epoch = 2;
        *intent_id = "entry-2".into();
        *effective_at_ms = 140;
        *available_at_ms = 141;
    }
    ledger.apply(next).unwrap();
    assert_eq!(ledger.view().position_epoch, Some(2));
}

#[test]
fn same_fill_conflict_and_retries_after_close_do_not_append() {
    use futures_lab::{Error, LedgerOutcome};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    let event = open(PositionSide::Long);
    ledger.apply(event.clone()).unwrap();
    ledger.apply(finish()).unwrap();
    let final_fill = close("all", "0.01", 120);
    ledger.apply(final_fill.clone()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let pin = ledger.pin();
    assert_eq!(
        ledger.apply(event.clone()).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 1 }
    );
    assert_eq!(
        ledger.apply(final_fill).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 3 }
    );
    let mut conflict = event;
    if let LedgerEvent::OpenFill { price, .. } = &mut conflict {
        *price = d("1999");
    }
    assert!(matches!(ledger.apply(conflict), Err(Error::LedgerConflict)));
    assert_eq!(ledger.pin(), pin);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn fee_correction_appends_and_is_revision_bound() {
    use futures_lab::{Error, LedgerOutcome, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("all", "0.01", 120)).unwrap();
    let prefix = std::fs::read(&path).unwrap();
    let old_pin = ledger.pin();
    let correction = LedgerEvent::CorrectFee {
        position_epoch: 1,
        intent_id: "entry-1".into(),
        fill_id: "fill-1".into(),
        correction_id: "correction-1".into(),
        expected_revision: 1,
        corrected_fee_rate: d("0.0005"),
        available_at_ms: 130,
    };
    ledger.apply(correction.clone()).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("100.97845"));
    assert_eq!(ledger.view().fees_paid, d("0.02155"));
    assert_eq!(ledger.view().realized_pnl, d("1"));
    assert_eq!(ledger.entries()[3].row.corrected_ordinal, Some(1));
    assert_eq!(ledger.entries()[3].row.fee_delta, d("-0.001"));
    assert_eq!(ledger.entries()[3].row.cash_delta, d("0.001"));
    assert!(std::fs::read(&path).unwrap().starts_with(&prefix));
    let pin = ledger.pin();
    let view = ledger.view().clone();
    drop(ledger);
    let mut restored = open_ledger(&path, Some(&old_pin)).unwrap();
    assert_eq!(restored.pin(), pin);
    assert_eq!(restored.view(), &view);
    assert_eq!(
        restored.apply(correction.clone()).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 4 }
    );
    let mut wrong = correction;
    if let LedgerEvent::CorrectFee {
        correction_id,
        available_at_ms,
        ..
    } = &mut wrong
    {
        *correction_id = "correction-2".into();
        *available_at_ms = 140;
    }
    assert!(matches!(
        restored.apply(wrong.clone()),
        Err(Error::LedgerConflict)
    ));
    if let LedgerEvent::CorrectFee {
        expected_revision,
        corrected_fee_rate,
        ..
    } = &mut wrong
    {
        *expected_revision = 2;
        *corrected_fee_rate = d("0.0006");
    }
    restored.apply(wrong).unwrap();
    assert_eq!(restored.view().fees_paid, d("0.02355"));
    assert_eq!(restored.view().wallet_balance, d("100.97645"));
}

#[test]
fn losing_close_is_recorded_even_if_balance_turns_negative() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Short)).unwrap();
    ledger.apply(finish()).unwrap();
    let mut exit = close("all", "0.01", 120);
    if let LedgerEvent::CloseFill { price, .. } = &mut exit {
        *price = d("20000");
    }
    ledger.apply(exit).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("-80.121"));
    assert_eq!(ledger.view().realized_pnl, d("-180"));
    assert_eq!(ledger.view().collateral, Decimal::ZERO);
    assert_eq!(ledger.view().free_balance, d("-80.121"));
}

#[test]
fn lock_and_create_are_exclusive_and_recovery_matches_continuous() {
    use futures_lab::{Error, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut holder = create_ledger(&path, spec()).unwrap();
    let genesis = holder.pin();
    holder.apply(open(PositionSide::Long)).unwrap();
    holder.apply(finish()).unwrap();
    assert!(matches!(open_ledger(&path, None), Err(Error::LedgerBusy)));
    assert!(matches!(
        create_ledger(&path, spec()),
        Err(Error::LedgerStorage)
    ));
    let checkpoint = holder.pin();
    let view = holder.view().clone();
    drop(holder);
    let mut resumed = open_ledger(&path, Some(&checkpoint)).unwrap();
    assert_eq!(resumed.view(), &view);
    resumed.apply(close("all", "0.01", 120)).unwrap();
    let final_pin = resumed.pin();
    let final_view = resumed.view().clone();
    drop(resumed);
    let recovered = open_ledger(&path, Some(&genesis)).unwrap();
    assert_eq!(recovered.pin(), final_pin);
    assert_eq!(recovered.view(), &final_view);
    let other_path = dir.path().join("other.ndjson");
    let mut uninterrupted = create_ledger(&other_path, spec()).unwrap();
    uninterrupted.apply(open(PositionSide::Long)).unwrap();
    uninterrupted.apply(finish()).unwrap();
    uninterrupted.apply(close("all", "0.01", 120)).unwrap();
    assert_eq!(uninterrupted.pin(), final_pin);
    assert_eq!(
        std::fs::read(path).unwrap(),
        std::fs::read(other_path).unwrap()
    );
}

#[test]
fn truncated_and_modified_journal_and_wrong_pin_fail_closed() {
    use futures_lab::{Error, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    let before = std::fs::read(&path).unwrap();
    ledger.apply(finish()).unwrap();
    let pin = ledger.pin();
    let bytes = std::fs::read(&path).unwrap();
    drop(ledger);
    let mut wrong = pin.clone();
    wrong.journal_sha256 = "f".repeat(64);
    assert!(matches!(
        open_ledger(&path, Some(&wrong)),
        Err(Error::LedgerIntegrity)
    ));
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(matches!(
        open_ledger(&path, None),
        Err(Error::LedgerIntegrity)
    ));
    std::fs::write(&path, &before).unwrap();
    assert!(matches!(
        open_ledger(&path, Some(&pin)),
        Err(Error::LedgerIntegrity)
    ));
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("99.989"));
    let changed = text.replacen("99.989", "99.999", 1);
    std::fs::write(&path, changed.as_bytes()).unwrap();
    assert!(matches!(
        open_ledger(&path, None),
        Err(Error::LedgerIntegrity)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), changed.as_bytes());
}

#[test]
fn replaced_file_blocks_even_duplicates_without_mutating_state() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let previous = dir.path().join("old.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    let event = open(PositionSide::Long);
    ledger.apply(event.clone()).unwrap();
    let pin = ledger.pin();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::rename(&path, &previous).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(ledger.apply(event), Err(Error::LedgerStorage)));
    assert!(matches!(ledger.apply(finish()), Err(Error::LedgerStorage)));
    assert!(ledger.requires_recovery());
    assert_eq!(ledger.pin(), pin);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(std::fs::read(&previous).unwrap(), bytes);
}

#[test]
fn independent_process_exit_preserves_confirmed_rows() {
    use futures_lab::{LedgerOutcome, open_ledger};
    const CHILD: &str = "FUTURES_LAB_LEDGER_TEST_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = std::path::PathBuf::from(path);
        let mut ledger = create_ledger(&path, spec()).unwrap();
        ledger.apply(open(PositionSide::Long)).unwrap();
        ledger.apply(finish()).unwrap();
        std::process::exit(77);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env(CHILD, &path)
        .args([
            "--exact",
            "independent_process_exit_preserves_confirmed_rows",
        ])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(77));
    let mut ledger = open_ledger(&path, None).unwrap();
    assert_eq!(ledger.pin().rows, 2);
    assert_eq!(
        ledger.apply(open(PositionSide::Long)).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 1 }
    );
    ledger.apply(close("all", "0.01", 120)).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("100.97745"));
}

#[test]
fn invalid_scales_future_effective_and_clock_regression_are_not_written() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    let mut invalid = open(PositionSide::Long);
    if let LedgerEvent::OpenFill { quantity, .. } = &mut invalid {
        *quantity = d("0.000000001");
    }
    assert!(matches!(ledger.apply(invalid), Err(Error::InvalidLedger)));
    let mut future = open(PositionSide::Long);
    if let LedgerEvent::OpenFill {
        available_at_ms, ..
    } = &mut future
    {
        *available_at_ms = 99;
    }
    assert!(matches!(ledger.apply(future), Err(Error::LedgerClock)));
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    let pin = ledger.pin();
    let bytes = std::fs::read(&path).unwrap();
    let mark = LedgerEvent::Mark {
        position_epoch: 1,
        mark_id: "earlier".into(),
        price: d("2000"),
        effective_at_ms: 100,
        available_at_ms: 101,
    };
    assert!(matches!(ledger.apply(mark), Err(Error::LedgerClock)));
    assert_eq!(ledger.pin(), pin);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn normalized_money_bytes_are_verified_and_journal_cash_reconciles() {
    use futures_lab::{Error, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("all", "0.01", 120)).unwrap();
    let sum: Decimal = ledger.entries().iter().map(|e| e.row.cash_delta).sum();
    assert_eq!(
        ledger.spec().initial_balance + sum,
        ledger.view().wallet_balance
    );
    let pin = ledger.pin();
    let text = std::fs::read_to_string(&path).unwrap();
    drop(ledger);
    assert!(text.contains("\"quantity\":\"0.01\""));
    let changed = text.replacen("\"quantity\":\"0.01\"", "\"quantity\":\"0.010\"", 1);
    std::fs::write(&path, changed).unwrap();
    assert!(matches!(
        open_ledger(&path, Some(&pin)),
        Err(Error::LedgerIntegrity)
    ));
    let changed = text.replacen(
        "\"initial_balance\":\"100\"",
        "\"initial_balance\":\"100.0\"",
        1,
    );
    assert_ne!(changed, text);
    std::fs::write(&path, changed).unwrap();
    assert!(matches!(
        open_ledger(&path, Some(&pin)),
        Err(Error::LedgerIntegrity)
    ));
}

#[test]
fn arithmetic_overflow_does_not_start_or_mutate_position() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    let mut huge = open(PositionSide::Long);
    if let LedgerEvent::OpenFill {
        quantity, price, ..
    } = &mut huge
    {
        *quantity = Decimal::MAX;
        *price = Decimal::MAX;
    }
    let bytes = std::fs::read(&path).unwrap();
    let pin = ledger.pin();
    assert!(matches!(ledger.apply(huge), Err(Error::Arithmetic)));
    assert_eq!(ledger.pin(), pin);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(ledger.view().position_epoch, None);
    assert!(!ledger.requires_recovery());
}

fn settle(epoch: u64, settlement_ms: u64, rate: &str, mark: &str, as_of_ms: u64) -> LedgerEvent {
    LedgerEvent::SettleFunding {
        position_epoch: epoch,
        symbol: "BTCUSDT".into(),
        settled: futures_lab::SettledFunding {
            settlement_ms,
            settled_rate: d(rate),
            available_at_ms: settlement_ms + 1,
            receipt: format!("settled-{settlement_ms}.json"),
        },
        mark: futures_lab::FundingMark {
            price: d(mark),
            effective_at_ms: settlement_ms,
            available_at_ms: settlement_ms + 1,
            source_ref: format!("mark-{settlement_ms}"),
        },
        fills_complete_through_ms: settlement_ms + 5_000,
        available_at_ms: as_of_ms,
    }
}

#[test]
fn funding_is_signed_once() {
    use futures_lab::LedgerOutcome;
    let dir = tempfile::tempdir().unwrap();
    let mut long = create_ledger(&dir.path().join("long.ndjson"), spec()).unwrap();
    let mut short = create_ledger(&dir.path().join("short.ndjson"), spec()).unwrap();
    let funding = settle(1, 20_000, "0.0001", "2050", 25_001);
    for (ledger, side, expected) in [
        (&mut long, PositionSide::Long, d("-0.00205")),
        (&mut short, PositionSide::Short, d("0.00205")),
    ] {
        ledger.apply(open(side)).unwrap();
        ledger.apply(finish()).unwrap();
        ledger.apply(funding.clone()).unwrap();
        assert_eq!(ledger.view().funding_net, expected);
        let before = ledger.pin();
        assert_eq!(
            ledger.apply(funding.clone()).unwrap(),
            LedgerOutcome::Duplicate { ordinal: 3 }
        );
        assert_eq!(ledger.pin(), before);
        ledger.apply(close("all", "0.01", 30_000)).unwrap();
    }
    assert_eq!(long.view().wallet_balance, d("100.97540"));
    assert_eq!(short.view().wallet_balance, d("98.97950"));
}

#[test]
fn negative_rate_reverses_sign_and_multiple_settlements_survive_restart() {
    use futures_lab::{LedgerOutcome, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    let first = settle(1, 20_000, "0.0001", "2050", 25_001);
    let second = settle(1, 45_000, "-0.0002", "2050", 50_001);
    ledger.apply(first.clone()).unwrap();
    let pin = ledger.pin();
    drop(ledger);
    let mut ledger = open_ledger(&path, Some(&pin)).unwrap();
    assert_eq!(
        ledger.apply(first).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 3 }
    );
    ledger.apply(second.clone()).unwrap();
    assert_eq!(ledger.view().funding_net, d("0.00205"));
    assert_eq!(
        ledger.entries()[3].row.funding.as_ref().unwrap().cash_flow,
        d("0.00410")
    );
    assert_eq!(ledger.view().fees_paid, d("0.011"));
    assert_eq!(ledger.view().realized_pnl, Decimal::ZERO);
    let pin = ledger.pin();
    drop(ledger);
    let mut ledger = open_ledger(&path, Some(&pin)).unwrap();
    assert_eq!(
        ledger.apply(second).unwrap(),
        LedgerOutcome::Duplicate { ordinal: 4 }
    );
    ledger.apply(close("all", "0.01", 55_000)).unwrap();
    assert_eq!(ledger.view().wallet_balance, d("100.97950"));
    assert_eq!(ledger.entries().last().unwrap().row.version, 2);
    let sum: Decimal = ledger.entries().iter().map(|e| e.row.cash_delta).sum();
    assert_eq!(
        ledger.spec().initial_balance + sum,
        ledger.view().wallet_balance
    );

    let mut short = create_ledger(&dir.path().join("short-negative.ndjson"), spec()).unwrap();
    short.apply(open(PositionSide::Short)).unwrap();
    short.apply(finish()).unwrap();
    short
        .apply(settle(1, 20_000, "-0.0001", "2050", 25_001))
        .unwrap();
    assert_eq!(short.view().funding_net, d("-0.00205"));
}

#[test]
fn inclusive_boundary_uses_both_quantities_and_worst_cash_flow() {
    let dir = tempfile::tempdir().unwrap();
    let mut long = create_ledger(&dir.path().join("long.ndjson"), spec()).unwrap();
    let mut short = create_ledger(&dir.path().join("short.ndjson"), spec()).unwrap();
    for (ledger, side, selected, flow) in [
        (&mut long, PositionSide::Long, d("0.01"), d("-0.00205")),
        (&mut short, PositionSide::Short, d("0.004"), d("0.00082")),
    ] {
        ledger.apply(open(side)).unwrap();
        ledger.apply(finish()).unwrap();
        ledger.apply(close("lower", "0.004", 15_000)).unwrap();
        ledger.apply(close("upper", "0.002", 25_000)).unwrap();
        ledger
            .apply(settle(1, 20_000, "0.0001", "2050", 25_002))
            .unwrap();
        let allocation = ledger
            .entries()
            .last()
            .unwrap()
            .row
            .funding
            .as_ref()
            .unwrap();
        assert_eq!(allocation.boundary_fills, 2);
        assert_eq!(allocation.quantity_at_settlement, d("0.006"));
        assert_eq!(allocation.min_quantity, d("0.004"));
        assert_eq!(allocation.max_quantity, d("0.01"));
        assert_eq!(allocation.selected_quantity, selected);
        assert_eq!(allocation.cash_flow, flow);
        assert_eq!(allocation.cash_if_min_quantity.abs(), d("0.00082"));
        assert_eq!(allocation.cash_if_max_quantity.abs(), d("0.00205"));
    }
}

#[test]
fn boundary_open_may_be_excluded_and_zero_credit_is_still_booked() {
    use futures_lab::{LedgerOutcome, open_ledger};
    let dir = tempfile::tempdir().unwrap();
    for (side, flow, selected) in [
        (PositionSide::Long, d("-0.00205"), d("0.01")),
        (PositionSide::Short, Decimal::ZERO, Decimal::ZERO),
    ] {
        let path = dir.path().join(format!("{side:?}.ndjson"));
        let mut ledger = create_ledger(&path, spec()).unwrap();
        let mut opening = open(side);
        if let LedgerEvent::OpenFill {
            effective_at_ms,
            available_at_ms,
            ..
        } = &mut opening
        {
            *effective_at_ms = 25_000;
            *available_at_ms = 25_001;
        }
        let mut finished = finish();
        if let LedgerEvent::FinishOpening {
            available_at_ms, ..
        } = &mut finished
        {
            *available_at_ms = 25_002;
        }
        ledger.apply(opening).unwrap();
        ledger.apply(finished).unwrap();
        let event = settle(1, 20_000, "0.0001", "2050", 25_003);
        ledger.apply(event.clone()).unwrap();
        let allocation = ledger.entries()[2].row.funding.as_ref().unwrap();
        assert_eq!(allocation.min_quantity, Decimal::ZERO);
        assert_eq!(allocation.max_quantity, d("0.01"));
        assert_eq!(allocation.quantity_at_settlement, Decimal::ZERO);
        assert_eq!(allocation.selected_quantity, selected);
        assert_eq!(allocation.cash_flow, flow);
        let pin = ledger.pin();
        drop(ledger);
        let mut ledger = open_ledger(&path, Some(&pin)).unwrap();
        assert_eq!(
            ledger.apply(event).unwrap(),
            LedgerOutcome::Duplicate { ordinal: 3 }
        );
    }
}

#[test]
fn fills_outside_window_are_not_ambiguous_and_new_late_fill_is_rejected() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("before", "0.004", 14_999)).unwrap();
    ledger.apply(close("after", "0.002", 25_001)).unwrap();
    ledger
        .apply(settle(1, 20_000, "0.0001", "2050", 25_003))
        .unwrap();
    let allocation = ledger
        .entries()
        .last()
        .unwrap()
        .row
        .funding
        .as_ref()
        .unwrap();
    assert_eq!(allocation.boundary_fills, 0);
    assert_eq!(allocation.min_quantity, d("0.006"));
    assert_eq!(allocation.max_quantity, d("0.006"));
    assert_eq!(allocation.cash_flow, d("-0.00123"));
    assert_eq!(ledger.view().open_quantity, d("0.004"));

    let mut other = create_ledger(&dir.path().join("other.ndjson"), spec()).unwrap();
    other.apply(open(PositionSide::Long)).unwrap();
    other.apply(finish()).unwrap();
    other
        .apply(settle(1, 20_000, "0.0001", "2050", 25_001))
        .unwrap();
    let pin = other.pin();
    let mut late = close("late", "0.001", 25_000);
    if let LedgerEvent::CloseFill {
        available_at_ms, ..
    } = &mut late
    {
        *available_at_ms = 26_000;
    }
    assert!(matches!(other.apply(late), Err(Error::LedgerClock)));
    assert_eq!(other.pin(), pin);
}

#[test]
fn debit_uses_free_then_own_collateral_and_partial_release_stays_exact() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    let mut opening = open(PositionSide::Long);
    if let LedgerEvent::OpenFill { collateral, .. } = &mut opening {
        *collateral = d("99.96");
    }
    ledger.apply(opening).unwrap();
    ledger.apply(finish()).unwrap();
    ledger
        .apply(settle(1, 20_000, "0.01", "2000", 25_001))
        .unwrap();
    let a = ledger.entries()[2].row.funding.as_ref().unwrap();
    assert_eq!(a.cash_flow, d("-0.2"));
    assert_eq!(a.free_debit, d("0.009"));
    assert_eq!(a.collateral_debit, d("0.191"));
    assert_eq!(a.uncovered_debit, Decimal::ZERO);
    assert!(a.requires_margin_reassessment);
    assert_eq!(ledger.view().wallet_balance, d("99.789"));
    assert_eq!(ledger.view().collateral, d("99.769"));
    assert_eq!(ledger.view().free_balance, Decimal::ZERO);
    ledger.apply(close("first", "0.004", 30_000)).unwrap();
    assert_eq!(ledger.view().collateral, d("59.8614"));
    assert_eq!(ledger.view().free_balance, d("40.31098"));
    ledger
        .apply(settle(1, 45_000, "0.5", "20000", 50_001))
        .unwrap();
    let a = ledger
        .entries()
        .last()
        .unwrap()
        .row
        .funding
        .as_ref()
        .unwrap();
    assert_eq!(a.cash_flow, d("-60"));
    assert_eq!(a.free_debit, d("40.31098"));
    assert_eq!(a.collateral_debit, d("19.68902"));
    assert_eq!(ledger.view().collateral, d("40.17238"));
    assert_eq!(ledger.view().free_balance, Decimal::ZERO);
    ledger.apply(close("second", "0.003", 55_000)).unwrap();
    assert_eq!(ledger.view().collateral, d("20.08619"));
    ledger.apply(close("third", "0.003", 60_000)).unwrap();
    assert_eq!(ledger.view().collateral, Decimal::ZERO);
    assert_eq!(ledger.view().close_reserve, Decimal::ZERO);
    assert_eq!(ledger.view().wallet_balance, d("40.77745"));
    assert_eq!(ledger.view().funding_net, d("-60.2"));
    assert_eq!(ledger.view().fees_paid, d("0.02255"));
    assert_eq!(ledger.view().realized_pnl, d("1"));
}

#[test]
fn unfunded_debit_is_not_clipped_or_hidden_as_liquidation() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger
        .apply(settle(1, 20_000, "0.5", "100000", 25_001))
        .unwrap();
    let a = ledger.entries()[2].row.funding.as_ref().unwrap();
    assert_eq!(a.cash_flow, d("-500"));
    assert_eq!(a.free_debit, d("79.969"));
    assert_eq!(a.collateral_debit, d("20"));
    assert_eq!(a.uncovered_debit, d("400.031"));
    assert!(a.requires_margin_reassessment);
    assert_eq!(ledger.view().wallet_balance, d("-400.011"));
    assert_eq!(ledger.view().free_balance, d("-400.031"));
    assert_eq!(ledger.view().open_quantity, d("0.01"));
    assert_eq!(ledger.view().position_epoch, Some(1));
}

#[test]
fn late_settlement_after_close_does_not_consume_new_epoch_margin() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("all", "0.01", 30_000)).unwrap();
    let old_prefix = ledger.entries().to_vec();
    let mut next = open(PositionSide::Short);
    if let LedgerEvent::OpenFill {
        position_epoch,
        intent_id,
        effective_at_ms,
        available_at_ms,
        collateral,
        ..
    } = &mut next
    {
        *position_epoch = 2;
        *intent_id = "entry-2".into();
        *effective_at_ms = 40_000;
        *available_at_ms = 40_001;
        *collateral = d("100.94");
    }
    ledger.apply(next).unwrap();
    let mut finished = finish();
    if let LedgerEvent::FinishOpening {
        position_epoch,
        intent_id,
        available_at_ms,
        ..
    } = &mut finished
    {
        *position_epoch = 2;
        *intent_id = "entry-2".into();
        *available_at_ms = 40_002;
    }
    ledger.apply(finished).unwrap();
    ledger
        .apply(settle(1, 20_000, "0.01", "2000", 40_003))
        .unwrap();
    let a = ledger
        .entries()
        .last()
        .unwrap()
        .row
        .funding
        .as_ref()
        .unwrap();
    assert_eq!(a.cash_flow, d("-0.2"));
    assert_eq!(a.collateral_debit, Decimal::ZERO);
    assert!(a.uncovered_debit > Decimal::ZERO);
    assert_eq!(ledger.view().collateral, d("100.94"));
    assert_eq!(ledger.view().position_epoch, Some(2));
    assert_eq!(ledger.entries()[..old_prefix.len()], old_prefix);
}

#[test]
fn different_epochs_in_window_select_single_worst_account_settlement() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("all", "0.01", 19_000)).unwrap();
    let mut next = open(PositionSide::Short);
    if let LedgerEvent::OpenFill {
        position_epoch,
        intent_id,
        effective_at_ms,
        available_at_ms,
        ..
    } = &mut next
    {
        *position_epoch = 2;
        *intent_id = "entry-2".into();
        *effective_at_ms = 21_000;
        *available_at_ms = 21_001;
    }
    ledger.apply(next).unwrap();
    let event = settle(2, 20_000, "0.0001", "2050", 25_001);
    ledger.apply(event.clone()).unwrap();
    let allocation = ledger
        .entries()
        .last()
        .unwrap()
        .row
        .funding
        .as_ref()
        .unwrap();
    assert_eq!(allocation.position_epoch, 1);
    assert_eq!(allocation.cash_flow, d("-0.00205"));
    assert_eq!(allocation.alternatives.len(), 2);
    assert_eq!(allocation.alternatives[0].position_epoch, 1);
    assert_eq!(allocation.alternatives[1].position_epoch, 2);
    assert_eq!(
        allocation.alternatives[1].cash_if_max_quantity,
        d("0.00205")
    );
    assert_eq!(allocation.alternatives[1].cash_flow, Decimal::ZERO);
    let pin = ledger.pin();
    assert!(matches!(
        ledger.apply(settle(1, 20_000, "0.0001", "2050", 25_001)),
        Err(Error::LedgerConflict)
    ));
    assert_eq!(
        ledger.apply(event).unwrap(),
        futures_lab::LedgerOutcome::Duplicate { ordinal: 5 }
    );
    assert_eq!(ledger.pin(), pin);
}

#[test]
fn unknown_mark_incomplete_fills_and_conflicting_settlement_are_rejected() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.ndjson");
    let mut ledger = create_ledger(&path, spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    let before = ledger.pin();
    let bytes = std::fs::read(&path).unwrap();
    let good = settle(1, 20_000, "0.0001", "2050", 25_001);
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding { mark, .. } = &mut wrong {
        mark.effective_at_ms = 19_999;
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding { mark, .. } = &mut wrong {
        mark.source_ref.clear();
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding { settled, .. } = &mut wrong {
        settled.available_at_ms = 25_002;
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding {
        fills_complete_through_ms,
        ..
    } = &mut wrong
    {
        *fills_complete_through_ms = 24_999;
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding {
        fills_complete_through_ms,
        ..
    } = &mut wrong
    {
        *fills_complete_through_ms = 25_002;
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    let mut wrong = good.clone();
    if let LedgerEvent::SettleFunding { symbol, .. } = &mut wrong {
        *symbol = "ETHUSDT".into();
    }
    assert!(matches!(ledger.apply(wrong), Err(Error::LedgerFunding)));
    assert!(matches!(
        ledger.apply(settle(2, 20_000, "0.0001", "2050", 25_001)),
        Err(Error::LedgerFundingPosition)
    ));
    assert_eq!(ledger.pin(), before);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    ledger.apply(good).unwrap();
    let pin = ledger.pin();
    assert!(matches!(
        ledger.apply(settle(1, 20_000, "0.0002", "2050", 25_001)),
        Err(Error::LedgerConflict)
    ));
    assert_eq!(ledger.pin(), pin);
}

#[test]
fn actual_t09_v1_journal_bytes_and_pin_are_unchanged_before_v2_append() {
    use futures_lab::open_ledger;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.ndjson");
    let legacy = include_bytes!("fixtures/t09-ledger-v1.ndjson");
    let pin: futures_lab::LedgerPin =
        serde_json::from_slice(include_bytes!("fixtures/t09-ledger-v1-pin.json")).unwrap();
    std::fs::write(&path, legacy).unwrap();
    let mut ledger = open_ledger(&path, Some(&pin)).unwrap();
    assert_eq!(ledger.pin(), pin);
    assert_eq!(ledger.view().wallet_balance, d("99.989"));
    assert_eq!(ledger.view().funding_net, Decimal::ZERO);
    ledger
        .apply(settle(1, 20_000, "0.0001", "2050", 25_001))
        .unwrap();
    assert_eq!(ledger.entries()[0].row.version, 1);
    assert_eq!(ledger.entries()[1].row.version, 1);
    assert_eq!(ledger.entries()[2].row.version, 2);
    assert!(std::fs::read(&path).unwrap().starts_with(legacy));
    let after = ledger.pin();
    let view = ledger.view().clone();
    drop(ledger);
    let recovered = open_ledger(&path, Some(&after)).unwrap();
    assert_eq!(recovered.view(), &view);
    assert_eq!(recovered.pin(), after);
}

#[test]
fn same_funding_then_partial_exit_is_identical_to_full_exit() {
    use futures_lab::open_ledger;
    let dir = tempfile::tempdir().unwrap();
    let mut full = create_ledger(&dir.path().join("full.ndjson"), spec()).unwrap();
    let path = dir.path().join("partial.ndjson");
    let mut partial = create_ledger(&path, spec()).unwrap();
    for ledger in [&mut full, &mut partial] {
        ledger.apply(open(PositionSide::Long)).unwrap();
        ledger.apply(finish()).unwrap();
        ledger
            .apply(settle(1, 20_000, "0.0001", "2050", 25_001))
            .unwrap();
    }
    full.apply(close("all", "0.01", 30_000)).unwrap();
    partial.apply(close("first", "0.004", 30_000)).unwrap();
    let pin = partial.pin();
    drop(partial);
    let mut partial = open_ledger(&path, Some(&pin)).unwrap();
    partial.apply(close("second", "0.006", 40_000)).unwrap();
    assert_eq!(partial.view(), full.view());
    assert_eq!(partial.view().wallet_balance, d("100.97540"));
    assert_eq!(partial.view().funding_net, d("-0.00205"));
}

#[test]
fn no_exposure_outside_epoch_and_zero_published_rate_are_distinct() {
    use futures_lab::Error;
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = create_ledger(&dir.path().join("ledger.ndjson"), spec()).unwrap();
    ledger.apply(open(PositionSide::Long)).unwrap();
    ledger.apply(finish()).unwrap();
    ledger.apply(close("all", "0.01", 10_000)).unwrap();
    let before = ledger.pin();
    assert!(matches!(
        ledger.apply(settle(1, 20_000, "0", "2050", 25_001)),
        Err(Error::LedgerFundingPosition)
    ));
    assert_eq!(ledger.pin(), before);

    let mut zero = create_ledger(&dir.path().join("zero.ndjson"), spec()).unwrap();
    zero.apply(open(PositionSide::Long)).unwrap();
    zero.apply(finish()).unwrap();
    zero.apply(settle(1, 20_000, "0", "2050", 25_001)).unwrap();
    assert_eq!(zero.entries()[2].row.version, 2);
    assert_eq!(
        zero.entries()[2]
            .row
            .funding
            .as_ref()
            .unwrap()
            .selected_quantity,
        d("0.01")
    );
    assert_eq!(zero.entries()[2].row.cash_delta, Decimal::ZERO);
    assert_eq!(zero.view().funding_net, Decimal::ZERO);
}
