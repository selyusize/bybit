use futures_lab::{
    DatasetAvailability, DatasetClass, DatasetPartition, DatasetRecord, DatasetRecordKind,
    DatasetSpec, seal_dataset,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const HOUR: u64 = 3_600_000;
const WEEK: u64 = 168 * HOUR;
const BASE: u64 = 489_000 * HOUR;

fn run(args: &[&Path], mode: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .env_clear()
        .arg(mode)
        .args(args)
        .output()
        .unwrap()
}

fn fixture(root: &Path, hours: u64, missing: Option<u64>) -> std::path::PathBuf {
    fixture_with(root, hours, missing, false, BASE)
}

fn fixture_with(
    root: &Path,
    hours: u64,
    missing: Option<u64>,
    short: bool,
    anchor: u64,
) -> std::path::PathBuf {
    let partition = DatasetPartition::Preparation;
    let end = BASE + hours * HOUR;
    let cutoff = (end + HOUR).max(BASE + 30 * HOUR);
    fs::create_dir(root.join(partition.path_name())).unwrap();
    let mut records = Vec::new();
    let signal_hour = if short && hours >= 168 { 166 } else { 20 };
    for i in 0..hours {
        for mark in [false, true] {
            if Some(i) == missing && !mark {
                continue;
            }
            let (o, h, l, c) = match (short, i) {
                (true, j) if j == signal_hour => ("96", "100", "95", "96"),
                (true, j) if j > signal_hour && hours >= 168 => ("97", "98", "96", "97"),
                (true, j) if j > signal_hour => ("95", "96", "94", "95"),
                _ => ("100", "101", "99", "100"),
            };
            records.push(Ok(DatasetRecord {
                source_ref: format!("flat-{i}-{mark}"),
                source_sha256: "a".repeat(64),
                sequence: i + 1,
                symbol: "ETHUSDT".into(),
                kind: if mark {DatasetRecordKind::MarkCandle} else {DatasetRecordKind::ContractCandle},
                start_ms: BASE + i * HOUR,
                effective_at_ms: BASE + (i + 1) * HOUR,
                available_at_ms: cutoff,
                payload: if mark {json!({"open":o,"high":h,"low":l,"close":c})}
                    else {json!({"open":o,"high":h,"low":l,"close":c,"volume_base":"1","turnover_quote":"100"})},
            }));
        }
    }
    let pin = seal_dataset(
        root,
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: BASE,
            end_exclusive_ms: end,
            exclusions: vec![],
        },
        records,
    )
    .unwrap();
    let mut scenario: Value =
        serde_json::from_str(include_str!("fixtures/f1-screen-template.json")).unwrap();
    scenario["dataset"] = serde_json::to_value(pin).unwrap();
    scenario["mode"]["financial_scenario"]["week_anchor_ms"] = json!(anchor);
    if short && hours >= 168 {
        scenario["intervals"][0]["value"]["anchor_ms"] = json!(BASE + HOUR);
    }
    scenario["request"]["end_exclusive_ms"] = json!(end);
    scenario["request"]["clock"]["archive_as_of_ms"] = json!(cutoff);
    scenario["request"]["clock"]["registered_at_ms"] = json!(cutoff + 1);
    scenario["request"]["run_as_of_ms"] = json!(cutoff + 2);
    let input = root.join("scenario.json");
    let journal = root.join("journal.ndjson");
    fs::write(&input, serde_json::to_vec(&scenario).unwrap()).unwrap();
    let result = run(&[root, &input, &journal], "screen");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    journal
}

fn report(journal: &Path) -> Value {
    let result = run(&[journal], "report");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn a_flat_week_stays_in_denominator() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336 + 1, None);
    let r = report(&journal);
    assert_eq!(r["model_version"], "screen-weekly-report-v1");
    assert_eq!(r["confirmation_eligible"], false);
    assert_eq!(r["weeks"].as_array().unwrap().len(), 3);
    assert_eq!(r["weeks"][0]["start_ms"], BASE);
    assert_eq!(r["weeks"][0]["end_exclusive_ms"], BASE + WEEK);
    assert_eq!(r["weeks"][0]["f1"]["return_fraction"]["minimum"], "0");
    assert_eq!(r["weeks"][0]["f1"]["status"], "below_target");
    assert_eq!(r["weeks"][1]["f1"]["status"], "below_target");
    assert_eq!(r["weeks"][2]["period"], "partial");
    assert_eq!(r["f1"]["full_weeks"], 2);
    assert_eq!(r["f1"]["below_target"], 2);
    assert_eq!(r["f1"]["unknown"], 0);
    assert_eq!(r["f1"]["target_status"], "not_met_in_scenario");
    assert!(r["current_rub"].is_null());
}

#[test]
fn data_gap_is_not_counted_as_a_success_or_zero_return() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, Some(40));
    let r = report(&journal);
    assert_eq!(r["weeks"][0]["missing_market_hours"], 1);
    assert_eq!(r["weeks"][0]["f1"]["status"], "unknown");
    assert!(r["weeks"][0]["f1"]["return_fraction"].is_null());
    assert_eq!(r["f1"]["unknown"], 1);
    assert_eq!(r["f1"]["target_status"], "unknown");
}

#[test]
fn report_rejects_truncated_journal_without_output() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 24, None);
    let bytes = fs::read(&journal).unwrap();
    fs::write(&journal, &bytes[..bytes.len() - 1]).unwrap();
    let r = run(&[&journal], "report");
    assert!(!r.status.success());
    assert!(r.stdout.is_empty());
}

#[test]
fn registered_anchor_is_not_moved_and_partial_weeks_are_excluded() {
    let root = tempfile::tempdir().unwrap();
    let anchor = BASE - WEEK - HOUR;
    let journal = fixture_with(root.path(), 337, None, false, anchor);
    let r = report(&journal);
    assert_eq!(r["week_anchor_ms"], anchor);
    assert_eq!(r["weeks"][0]["period"], "partial");
    assert_eq!(r["weeks"][0]["end_exclusive_ms"], BASE + WEEK - HOUR);
    assert_eq!(r["weeks"][1]["period"], "full");
    assert_eq!(r["weeks"][2]["period"], "partial");
    assert_eq!(r["f1"]["before_start_full_weeks"], 1);
    assert_eq!(r["f1"]["full_weeks"], 1);
    assert_eq!(r["f1"]["partial"], 2);
}

fn journal_rows(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn short_current_capital_uses_the_recorded_conditional_valuation() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 22, None, true, BASE);
    let rows = journal_rows(&journal);
    let resolution = rows.iter().find(|r| r["kind"] == "resolution").unwrap();
    assert_eq!(resolution["report"]["position"]["side"], "short");
    let last = &rows[rows.len() - 2]["report"]["financial"];
    assert!(!last["f1"]["valuation"]["equity"].is_null(), "{last}");
    let r = report(&journal);
    assert_eq!(r["current_usdt"]["source"], "conditional_mark_valuation");
    assert_eq!(r["current_usdt"]["effective_at_ms"], BASE + 22 * HOUR);
    assert_eq!(r["current_usdt"]["model_as_of_ms"], last["model_as_of_ms"]);
    assert_eq!(
        r["current_usdt"]["f1"]["equity"],
        last["f1"]["valuation"]["equity"]
    );
    assert_eq!(
        r["current_usdt"]["f2"]["equity"],
        last["f2"]["valuation"]["equity"]
    );
    assert_eq!(r["journal"]["summary"]["position_unresolved"], true);
    assert!(r["current_rub"].is_null());
}

#[test]
fn open_after_last_boundary_does_not_invent_a_current_equity() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 21, None, true, BASE);
    let r = report(&journal);
    assert_eq!(r["weeks"][0]["closing"]["f1"]["equity"]["minimum"], "100");
    assert_eq!(
        r["current_usdt"]["source"],
        "conditional_open_awaiting_valuation"
    );
    assert_eq!(r["current_usdt"]["effective_at_ms"], BASE + 21 * HOUR + 400);
    assert!(r["current_usdt"]["f1"]["equity"].is_null());
}

#[test]
fn report_rejects_resealed_invalid_valuation_range() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 22, None, true, BASE);
    let mut rows = journal_rows(&journal);
    let len = rows.len();
    let equity = &mut rows[len - 2]["report"]["financial"]["f1"]["valuation"]["equity"];
    assert!(!equity.is_null());
    equity["minimum"] = json!("9999");
    equity["maximum"] = json!("1");
    let mut prefix = Vec::new();
    for row in &rows[..len - 1] {
        prefix.extend(serde_json::to_vec(row).unwrap());
        prefix.push(b'\n');
    }
    rows[len - 1]["prefix_sha256"] = json!(hex::encode(Sha256::digest(&prefix)));
    prefix.extend(serde_json::to_vec(&rows[len - 1]).unwrap());
    prefix.push(b'\n');
    fs::write(&journal, prefix).unwrap();
    assert!(run(&[&journal], "verify-screen").status.success());
    let r = run(&[&journal], "report");
    assert!(!r.status.success());
    assert!(r.stdout.is_empty());
}

#[test]
fn negative_full_week_uses_recorded_short_equity() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 168, None, true, BASE);
    let r = report(&journal);
    assert_eq!(r["weeks"][0]["period"], "full");
    assert_eq!(
        r["weeks"][0]["f1"]["status"], "negative",
        "{}",
        r["weeks"][0]
    );
    assert_eq!(r["f1"]["negative"], 1);
    assert_eq!(r["f1"]["full_weeks"], 1);
    assert_eq!(r["f1"]["target_status"], "not_met_in_scenario");
}

#[test]
fn known_below_target_week_is_not_erased_by_later_unknown() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, Some(200));
    let r = report(&journal);
    assert_eq!(r["f1"]["full_weeks"], 2);
    assert_eq!(r["f1"]["below_target"], 1);
    assert_eq!(r["f1"]["unknown"], 1);
    assert_eq!(r["f1"]["target_status"], "not_met_in_scenario");
}
