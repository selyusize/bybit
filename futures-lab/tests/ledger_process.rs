mod ledger_fixture;

use futures_lab::{PositionSide, create_ledger};
use ledger_fixture::{close, d, finish, open, spec};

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
