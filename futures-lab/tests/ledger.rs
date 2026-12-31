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
