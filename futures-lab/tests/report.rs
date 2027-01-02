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
    fixture_with_funding(root, hours, missing, short, anchor, None)
}

fn fixture_with_funding(
    root: &Path,
    hours: u64,
    missing: Option<u64>,
    short: bool,
    anchor: u64,
    settled_rate: Option<&str>,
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
    if let Some(rate) = settled_rate {
        let at = BASE + 24 * HOUR;
        records.push(Ok(DatasetRecord {
            source_ref: "synthetic-settled-funding".into(),
            source_sha256: "d".repeat(64),
            sequence: 1,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::SettledFunding,
            start_ms: at,
            effective_at_ms: at,
            available_at_ms: cutoff,
            payload: json!({"settled_rate":rate}),
        }));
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
    let stats = &r["f1"]["statistics"];
    assert_eq!(stats["known_weeks"], 2);
    assert_eq!(stats["full_weeks"], 2);
    assert_eq!(stats["geometric_mean"]["minimum"], "0");
    assert_eq!(stats["cumulative_return"]["maximum"], "0");
    assert_eq!(stats["success_fraction"]["maximum"], "0");
    assert_eq!(stats["longest_below_target"]["minimum"], 2);
    assert_eq!(stats["longest_below_target"]["maximum"], 2);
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
    let stats = &r["f1"]["statistics"];
    assert_eq!(stats["full_weeks"], 1);
    assert_eq!(stats["unknown_weeks"], 1);
    assert!(stats["geometric_mean"].is_null());
    assert_eq!(stats["success_fraction"]["minimum"], "0");
    assert_eq!(stats["success_fraction"]["maximum"], "1");
    assert_eq!(stats["longest_below_target"]["minimum"], 0);
    assert_eq!(stats["longest_below_target"]["maximum"], 1);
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

#[test]
fn recorded_cost_components_are_not_charged_twice() {
    use rust_decimal::Decimal;
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 168, None, true, BASE);
    let r = report(&journal);
    let rows = journal_rows(&journal);
    let valuation = &rows[rows.len() - 2]["report"]["financial"]["f1"]["valuation"];
    let components = &r["current_usdt"]["f1"]["components"];
    for field in ["gross_pnl", "opening_fee", "closing_fee", "funding"] {
        assert_eq!(components[field], valuation[field], "{field}");
    }
    assert_eq!(r["weeks"][0]["closing"]["f1"]["components"], *components);
    let d = |v: &Value| v.as_str().unwrap().parse::<Decimal>().unwrap();
    let expected = Decimal::from(100) + d(&components["gross_pnl"])
        - d(&components["opening_fee"])
        - d(&components["closing_fee"])
        + d(&components["funding"]["minimum"]);
    assert_eq!(d(&r["current_usdt"]["f1"]["equity"]["minimum"]), expected);
    let dd = &r["f1"]["drawdown"];
    assert_eq!(
        d(&dd["maximum_sampled_fraction"]["minimum"]),
        Decimal::ONE - expected / Decimal::from(100)
    );
    assert_eq!(dd["risk_path_verified"], false);
}

#[test]
fn flat_assumption_and_missing_sample_are_distinct_in_drawdown() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, Some(40));
    let r = report(&journal);
    assert_eq!(r["current_usdt"]["f1"]["components"]["opening_fee"], "0");
    assert_eq!(r["current_usdt"]["f1"]["components"]["closing_fee"], "0");
    assert_eq!(
        r["f1"]["drawdown"]["maximum_sampled_fraction"]["minimum"],
        "0"
    );
    assert_eq!(r["weeks"][0]["missing_market_hours"], 1);
    assert_eq!(r["f1"]["drawdown"]["uncertain_observations"], 2);
    assert_eq!(r["f1"]["drawdown"]["complete_sampled_curve"], false);
}

#[test]
fn open_awaiting_valuation_does_not_invent_fee_breakdown() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 21, None, true, BASE);
    let r = report(&journal);
    assert!(r["current_usdt"]["f1"]["components"].is_null());
    assert_eq!(r["f1"]["drawdown"]["complete_sampled_curve"], false);
}

fn reseal(rows: &mut [Value], journal: &Path) {
    use sha2::{Digest, Sha256};
    let last = rows.len() - 1;
    let mut prefix = Vec::new();
    for row in &rows[..last] {
        prefix.extend(serde_json::to_vec(row).unwrap());
        prefix.push(b'\n');
    }
    rows[last]["prefix_sha256"] = json!(hex::encode(Sha256::digest(&prefix)));
    prefix.extend(serde_json::to_vec(&rows[last]).unwrap());
    prefix.push(b'\n');
    fs::write(journal, prefix).unwrap();
    assert!(run(&[journal], "verify-screen").status.success());
}

#[test]
fn report_rejects_resealed_cost_components_inconsistent_with_equity() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 22, None, true, BASE);
    let mut rows = journal_rows(&journal);
    let len = rows.len();
    let valuation = &mut rows[len - 2]["report"]["financial"]["f1"]["valuation"];
    assert!(!valuation["equity"].is_null());
    valuation["opening_fee"] = json!("500");
    reseal(&mut rows, &journal);
    let result = run(&[&journal], "report");
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
}

#[test]
fn unknown_resolution_after_last_observation_is_not_a_complete_curve() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 21, None, true, BASE);
    let mut rows = journal_rows(&journal);
    let len = rows.len();
    assert_eq!(rows[len - 2]["kind"], "resolution");
    rows[len - 2]["report"]["position"] = Value::Null;
    rows[len - 2]["report"]["entry"]["entry"]["outcome"] = json!("unknown");
    rows[len - 1]["summary"]["conditional_openings"] = json!(0);
    rows[len - 1]["summary"]["position_unresolved"] = json!(false);
    reseal(&mut rows, &journal);
    let r = report(&journal);
    assert_eq!(r["f1"]["drawdown"]["uncertain_resolutions"], 1);
    assert_eq!(r["f1"]["drawdown"]["complete_sampled_curve"], false);
}

#[test]
fn positive_and_negative_settled_funding_keep_recorded_sign_and_range() {
    use rust_decimal::Decimal;
    for rate in ["0.0001", "-0.0001"] {
        let root = tempfile::tempdir().unwrap();
        let journal = fixture_with_funding(root.path(), 26, None, true, BASE, Some(rate));
        let rows = journal_rows(&journal);
        let valuation = &rows[rows.len() - 2]["report"]["financial"]["f1"]["valuation"];
        assert!(!valuation.is_null());
        let r = report(&journal);
        let components = &r["current_usdt"]["f1"]["components"];
        assert_eq!(components["funding"], valuation["funding"]);
        let d = |v: &Value| v.as_str().unwrap().parse::<Decimal>().unwrap();
        let minimum = d(&components["funding"]["minimum"]);
        let maximum = d(&components["funding"]["maximum"]);
        if rate.starts_with('-') {
            assert!(maximum < Decimal::ZERO);
        } else {
            assert!(minimum > Decimal::ZERO);
        }
        let base = Decimal::from(100) + d(&components["gross_pnl"])
            - d(&components["opening_fee"])
            - d(&components["closing_fee"]);
        assert_eq!(
            d(&r["current_usdt"]["f1"]["equity"]["minimum"]),
            base + minimum
        );
        assert_eq!(
            d(&r["current_usdt"]["f1"]["equity"]["maximum"]),
            base + maximum
        );
    }
}

fn fx_quote(at: u64, rate: &str, fraction: &str, fixed: &str) -> Value {
    json!({
        "source_ref": "synthetic-fx-assumption",
        "effective_at_ms": at,
        "modeled_available_at_ms": at,
        "rub_per_usdt": rate,
        "fee_fraction": fraction,
        "fixed_fee_rub": fixed
    })
}

fn fx_input(journal: &Path) -> Value {
    let report = report(journal);
    json!({
        "format": "screen-rub-fx-v1",
        "journal_prefix_sha256": report["journal"]["prefix_sha256"],
        "scenarios": [{
            "scenario_id": "fixed-test",
            "registered_at_ms": report["run_as_of_ms"],
            "buy": fx_quote(BASE, "100", "0.01", "5"),
            "sell": {"kind":"fixed","quote":fx_quote(BASE,"110","0.02","10")}
        }]
    })
}

fn report_fx(journal: &Path, input: &Value) -> Output {
    let path = journal.with_file_name("fx.json");
    fs::write(&path, serde_json::to_vec(input).unwrap()).unwrap();
    run(&[journal, &path], "report")
}

#[test]
fn fx_scenarios_value_existing_usdt_without_resizing() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, None);
    let input = fx_input(&journal);
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(r["current_rub"].is_null());
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(scenario["initial_outlay"]["usdt"], "100");
    assert_eq!(scenario["initial_outlay"]["gross_rub"], "10000");
    assert_eq!(scenario["initial_outlay"]["fee_rub"], "105");
    assert_eq!(scenario["initial_outlay"]["spent_rub"], "10105");
    assert_eq!(
        scenario["weeks"][0]["opening"]["f1"]["rub"]["minimum"],
        "10105"
    );
    assert_eq!(scenario["current"]["f1"]["gross_rub"]["minimum"], "11000");
    assert_eq!(
        scenario["current"]["f1"]["conversion_fee_rub"]["maximum"],
        "230"
    );
    assert_eq!(scenario["current"]["f1"]["rub"]["minimum"], "10770");
    assert_eq!(
        scenario["current"]["f1"]["fx_effect_rub"]["minimum"],
        "1000"
    );
    assert_eq!(scenario["external_costs_included"], false);
    assert_eq!(scenario["tax_status"], "before_tax");
}

#[test]
fn three_fixed_fx_scenarios_preserve_identical_usdt_series_and_hash() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, None);
    let mut input = fx_input(&journal);
    let template = input["scenarios"][0].clone();
    input["scenarios"] = json!(["80", "100", "120"].map(|rate| {
        let mut scenario = template.clone();
        scenario["scenario_id"] = json!(rate);
        scenario["buy"] = fx_quote(BASE, rate, "0", "0");
        scenario["sell"]["quote"] = fx_quote(BASE, rate, "0", "0");
        scenario
    }));
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let expected_hash = hex::encode(Sha256::digest(serde_json::to_vec(&input).unwrap()));
    assert_eq!(r["rub_scenario_sha256"], expected_hash);
    for (i, initial) in ["8000", "10000", "12000"].iter().enumerate() {
        let scenario = &r["rub_scenarios"][i];
        assert_eq!(scenario["initial_outlay"]["spent_rub"], *initial);
        assert_eq!(scenario["current"]["f1"]["rub"]["minimum"], *initial);
        assert_eq!(scenario["initial_outlay"]["usdt"], "100");
        assert_eq!(scenario["actual_fx_verified"], false);
        assert_eq!(scenario["declared_registered_no_later_than_start"], false);
    }
    let base = report(&journal);
    for field in ["current_usdt", "weeks", "f1", "f2", "journal"] {
        assert_eq!(r[field], base[field], "{field}");
    }
    assert_eq!(result.stdout, report_fx(&journal, &input).stdout);
}

#[test]
fn exact_boundary_fx_quotes_do_not_use_late_or_future_values() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, None);
    let mut input = fx_input(&journal);
    let mut late = fx_quote(BASE + WEEK, "110", "0", "0");
    late["modeled_available_at_ms"] = json!(BASE + WEEK + 151);
    let final_quote = fx_quote(BASE + 2 * WEEK, "120", "0", "0");
    input["scenarios"][0]["sell"] = json!({"kind":"at_boundaries","quotes":[late,final_quote]});
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert!(scenario["weeks"][0]["closing"]["f1"]["rub"].is_null());
    assert_eq!(
        scenario["weeks"][0]["closing"]["f1"]["unknown"],
        "sell_quote_missing_or_unavailable"
    );
    assert_eq!(
        scenario["weeks"][0]["closing"],
        scenario["weeks"][1]["opening"]
    );
    assert_eq!(scenario["current"]["f1"]["rub"]["minimum"], "12000");
    input["scenarios"][0]["sell"]["quotes"][1]["rub_per_usdt"] = json!("80");
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let changed: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        changed["rub_scenarios"][0]["weeks"][0],
        scenario["weeks"][0]
    );
    assert_eq!(
        changed["rub_scenarios"][0]["current"]["f1"]["fx_effect_rub"]["minimum"],
        "-2000"
    );
    // A prior quote alone is not a quote at the next boundary.
    input["scenarios"][0]["sell"]["quotes"] = json!([fx_quote(BASE + WEEK, "110", "0", "0")]);
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let missing: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        missing["rub_scenarios"][0]["weeks"][0]["closing"]["f1"]["rub"]["minimum"],
        "11000"
    );
    assert!(missing["rub_scenarios"][0]["current"]["f1"]["rub"].is_null());
}

#[test]
fn invalid_fx_inputs_fail_without_a_partial_report() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 24, None);
    let original = fx_input(&journal);
    let mut cases = Vec::new();
    let mut wrong_pin = original.clone();
    wrong_pin["journal_prefix_sha256"] = json!("a".repeat(64));
    cases.push(wrong_pin);
    let mut future = original.clone();
    future["scenarios"][0]["registered_at_ms"] = json!(u64::MAX);
    cases.push(future);
    let mut numeric = original.clone();
    numeric["scenarios"][0]["buy"]["rub_per_usdt"] = json!(100);
    cases.push(numeric);
    let mut zero = original.clone();
    zero["scenarios"][0]["sell"]["quote"]["rub_per_usdt"] = json!("0");
    cases.push(zero);
    let mut bad_fee = original.clone();
    bad_fee["scenarios"][0]["sell"]["quote"]["fee_fraction"] = json!("1");
    cases.push(bad_fee);
    let mut late_buy = original.clone();
    late_buy["scenarios"][0]["buy"]["modeled_available_at_ms"] = json!(BASE + 1);
    cases.push(late_buy);
    let mut duplicate_scenario = original.clone();
    duplicate_scenario["scenarios"] = json!([original["scenarios"][0], original["scenarios"][0]]);
    cases.push(duplicate_scenario);
    let mut duplicate_quote = original.clone();
    duplicate_quote["scenarios"][0]["sell"] = json!({"kind":"at_boundaries","quotes":[fx_quote(BASE,"100","0","0"),fx_quote(BASE,"110","0","0")]});
    cases.push(duplicate_quote);
    let mut unexpected = original.clone();
    unexpected["scenarios"][0]["sell"]["quote"]["actual"] = json!(true);
    cases.push(unexpected);
    for (index, input) in cases.iter().enumerate() {
        let output = report_fx(&journal, input);
        assert!(!output.status.success(), "case {index}: {input}");
        assert!(output.stdout.is_empty(), "case {index}");
    }
    let bytes = fs::read(&journal).unwrap();
    fs::write(&journal, &bytes[..bytes.len() - 1]).unwrap();
    let output = report_fx(&journal, &original);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn fx_cannot_invent_open_short_equity_or_hide_unaffordable_conversion() {
    use rust_decimal::Decimal;
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 22, None, true, BASE);
    let mut input = fx_input(&journal);
    input["scenarios"][0]["sell"]["quote"] = fx_quote(BASE, "80", "0.01", "5");
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let d = |field: &Value| field.as_str().unwrap().parse::<Decimal>().unwrap();
    let usdt = &r["current_usdt"]["f1"]["equity"];
    let rub = &r["rub_scenarios"][0]["current"]["f1"];
    let low = d(&usdt["minimum"]);
    let high = d(&usdt["maximum"]);
    let gross = low * Decimal::from(80);
    assert_eq!(
        d(&rub["rub"]["minimum"]),
        gross - gross / Decimal::from(100) - Decimal::from(5)
    );
    assert_eq!(
        d(&rub["fx_effect_rub"]["minimum"]),
        high * Decimal::from(-20)
    );
    input["scenarios"][0]["sell"]["quote"]["fixed_fee_rub"] = json!("1000000");
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(r["rub_scenarios"][0]["current"]["f1"]["rub"].is_null());
    assert_eq!(
        r["rub_scenarios"][0]["current"]["f1"]["unknown"],
        "conversion_cost_exceeds_proceeds_or_precision"
    );

    let other = tempfile::tempdir().unwrap();
    let opening = fixture_with(other.path(), 21, None, true, BASE);
    let result = report_fx(&opening, &fx_input(&opening));
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        r["current_usdt"]["source"],
        "conditional_open_awaiting_valuation"
    );
    assert!(r["rub_scenarios"][0]["current"]["f1"]["rub"].is_null());
    assert_eq!(
        r["rub_scenarios"][0]["current"]["f1"]["unknown"],
        "usdt_equity_unknown"
    );
}

fn expense(id: &str, effective: u64, available: u64, amount: &str) -> Value {
    json!({
        "expense_id": id,
        "source_ref": "synthetic-project-cost",
        "allocation_method": "allocated_monthly_at_due_date",
        "currency": "RUB",
        "amount_rub": amount,
        "effective_at_ms": effective,
        "modeled_available_at_ms": available
    })
}

fn expense_input(journal: &Path) -> Value {
    let report = report(journal);
    let mut input = fx_input(journal);
    input["scenarios"][0]["buy"] = fx_quote(BASE, "100", "0", "0");
    input["scenarios"][0]["sell"]["quote"] = fx_quote(BASE, "100", "0", "0");
    input["scenarios"][0]["external_expenses"] = json!({
        "source_ref": "synthetic-registered-complete-expenses",
        "covered_from_ms": BASE,
        "covered_through_exclusive_ms": report["run_as_of_ms"],
        "modeled_available_at_ms": BASE,
        "entries": []
    });
    input
}

#[test]
fn monthly_external_cost_is_counted_once_across_week_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 5 * 168, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["external_expenses"]["entries"] = json!([expense(
        "server-month",
        BASE + 3 * WEEK,
        BASE + 3 * WEEK,
        "500"
    )]);
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(scenario["external_costs_included"], true);
    for (i, expected) in ["10000", "10000", "10000", "9500", "9500"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            scenario["weeks"][i]["closing"]["f1"]["net_after_expenses_rub"]["minimum"],
            *expected
        );
        assert_eq!(
            scenario["weeks"][i]["closing"]["f1"]["rub"]["minimum"],
            "10000"
        );
    }
    assert_eq!(scenario["current"]["expenses"]["cumulative_rub"], "500");
    assert_eq!(scenario["current"]["expenses"]["included_count"], 1);
    assert_eq!(
        scenario["current"]["f2"]["net_after_expenses_rub"]["minimum"],
        "9500"
    );
    assert_eq!(scenario["weeks"][4]["closing"], scenario["current"]);
    assert_eq!(r["current_usdt"]["f1"]["equity"]["minimum"], "100");
    for (i, expected) in ["0", "0", "0", "-0.05", "0"].iter().enumerate() {
        assert_eq!(
            scenario["weeks"][i]["f1"]["return_fraction"]["minimum"],
            *expected
        );
    }
    assert_eq!(scenario["f1"]["negative"], 1);
    assert_eq!(scenario["f1"]["below_target"], 4);
    assert_eq!(
        scenario["f1"]["statistics"]["cumulative_return"]["minimum"],
        "-0.05"
    );
    assert_eq!(
        scenario["f2"]["remaining_to_500000_rub"]["maximum"],
        "490500"
    );
}

#[test]
fn unknown_expenses_differ_from_registered_zero_and_partial_coverage() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, None);
    let known = expense_input(&journal);
    let mut missing = known.clone();
    missing["scenarios"][0]
        .as_object_mut()
        .unwrap()
        .remove("external_expenses");
    let result = report_fx(&journal, &missing);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(scenario["external_costs_included"], false);
    assert_eq!(scenario["current"]["f1"]["rub"]["minimum"], "10000");
    assert!(scenario["current"]["f1"]["net_after_expenses_rub"].is_null());
    assert_eq!(
        scenario["current"]["expenses"]["unknown"],
        "expenses_not_registered"
    );

    let result = report_fx(&journal, &known);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(scenario["external_costs_included"], true);
    assert_eq!(scenario["current"]["expenses"]["cumulative_rub"], "0");
    assert_eq!(scenario["current"]["expenses"]["included_count"], 0);
    assert_eq!(
        scenario["current"]["f1"]["net_after_expenses_rub"]["minimum"],
        "10000"
    );
    assert_eq!(scenario["actual_external_costs_verified"], false);

    let mut partial = known.clone();
    partial["scenarios"][0]["external_expenses"]["covered_through_exclusive_ms"] =
        json!(BASE + WEEK);
    let result = report_fx(&journal, &partial);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(
        scenario["weeks"][0]["closing"]["f1"]["net_after_expenses_rub"]["minimum"],
        "10000"
    );
    assert!(scenario["current"]["f1"]["net_after_expenses_rub"].is_null());
    assert_eq!(
        scenario["current"]["expenses"]["unknown"],
        "expense_coverage_incomplete"
    );
    assert_eq!(scenario["external_costs_included"], false);

    partial["scenarios"][0]["external_expenses"]["covered_through_exclusive_ms"] =
        json!(BASE + 2 * WEEK);
    partial["scenarios"][0]["external_expenses"]["modeled_available_at_ms"] =
        json!(BASE + WEEK + 151);
    let result = report_fx(&journal, &partial);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        r["rub_scenarios"][0]["weeks"][0]["closing"]["expenses"]["unknown"],
        "expense_coverage_not_available"
    );
    assert_eq!(
        r["rub_scenarios"][0]["current"]["f1"]["net_after_expenses_rub"]["minimum"],
        "10000"
    );
}

#[test]
fn late_cost_is_unknown_at_old_boundary_and_counted_when_available() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["external_expenses"]["entries"] = json!([
        expense("late-cost", BASE + WEEK - 1, BASE + WEEK + 151, "500"),
        expense(
            "same-time-2",
            BASE + 2 * WEEK - 1,
            BASE + 2 * WEEK - 1,
            "10.25"
        ),
        expense("same-time-1", BASE + 2 * WEEK - 1, BASE + WEEK, "0.75")
    ]);
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert!(scenario["weeks"][0]["closing"]["expenses"]["cumulative_rub"].is_null());
    assert_eq!(
        scenario["weeks"][0]["closing"]["expenses"]["unknown"],
        "due_expense_not_available"
    );
    assert!(scenario["weeks"][0]["closing"]["f1"]["net_after_expenses_rub"].is_null());
    assert_eq!(
        scenario["weeks"][0]["closing"],
        scenario["weeks"][1]["opening"]
    );
    assert_eq!(scenario["current"]["expenses"]["cumulative_rub"], "511");
    assert_eq!(scenario["current"]["expenses"]["included_count"], 3);
    assert_eq!(
        scenario["current"]["f1"]["net_after_expenses_rub"]["minimum"],
        "9489"
    );
    assert_eq!(scenario["external_costs_included"], false);
    input["scenarios"][0]["external_expenses"]["entries"][1]["amount_rub"] = json!("30.25");
    let output = report_fx(&journal, &input);
    assert!(output.status.success());
    let changed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        changed["rub_scenarios"][0]["weeks"][0],
        scenario["weeks"][0]
    );
}

#[test]
fn rub_capital_exhaustion_remains_visible_and_future_fx_does_not_restart_it() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["external_expenses"]["entries"] =
        json!([expense("all-capital", BASE, BASE, "10000")]);
    input["scenarios"][0]["sell"] = json!({"kind":"at_boundaries","quotes":[
        fx_quote(BASE + WEEK, "100", "0", "0"),
        fx_quote(BASE + 2 * WEEK, "200", "0", "0")
    ]});
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let scenario = &r["rub_scenarios"][0];
    assert_eq!(
        scenario["weeks"][0]["opening"]["expenses"]["cumulative_rub"],
        "0"
    );
    assert_eq!(
        scenario["weeks"][0]["opening"]["f1"]["net_after_expenses_rub"]["minimum"],
        "10000"
    );
    assert_eq!(
        scenario["weeks"][0]["closing"]["f1"]["net_after_expenses_rub"]["minimum"],
        "0"
    );
    assert_eq!(
        scenario["weeks"][0]["closing"],
        scenario["weeks"][1]["opening"]
    );
    assert_eq!(scenario["f1_exhaustion"]["possible_at_ms"], BASE + WEEK);
    assert_eq!(scenario["f1_exhaustion"]["definite_at_ms"], BASE + WEEK);
    assert_eq!(scenario["current"]["f1"]["rub"]["minimum"], "20000");
    assert!(scenario["current"]["f1"]["net_after_expenses_rub"].is_null());
    assert_eq!(
        scenario["current"]["f1"]["net_unknown"],
        "prior_possible_rub_capital_exhaustion"
    );
    assert_eq!(scenario["current"]["expenses"]["cumulative_rub"], "10000");
    assert_eq!(
        scenario["weeks"][0]["f1"]["return_fraction"]["minimum"],
        "-1"
    );
    assert!(scenario["weeks"][1]["f1"]["return_fraction"].is_null());
    assert_eq!(scenario["f1"]["target_status"], "not_met_in_scenario");
    assert!(scenario["f1"]["remaining_to_500000_rub"].is_null());
}

#[test]
fn malformed_external_cost_schedule_fails_without_partial_output() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 24, None);
    let mut original = expense_input(&journal);
    original["scenarios"][0]["external_expenses"]["entries"] =
        json!([expense("known", BASE + HOUR, BASE + HOUR, "500")]);
    let mut cases = Vec::new();
    for (field, invalid) in [
        ("expense_id", json!("")),
        ("allocation_method", json!(" ")),
        ("source_ref", json!("")),
        ("currency", json!("USDT")),
        ("amount_rub", json!(500)),
        ("amount_rub", json!("-500")),
        ("amount_rub", json!("0")),
        ("amount_rub", json!("1.001")),
        ("effective_at_ms", json!(BASE - 1)),
        ("effective_at_ms", json!(u64::MAX)),
        ("modeled_available_at_ms", json!(u64::MAX)),
        ("unexpected_field", json!(true)),
    ] {
        let mut input = original.clone();
        input["scenarios"][0]["external_expenses"]["entries"][0][field] = invalid;
        cases.push(input);
    }
    let mut duplicate = original.clone();
    duplicate["scenarios"][0]["external_expenses"]["entries"] = json!([
        expense("known", BASE + HOUR, BASE + HOUR, "500"),
        expense("known", BASE + 2 * HOUR, BASE + 2 * HOUR, "500")
    ]);
    cases.push(duplicate);
    let mut wrong_start = original.clone();
    wrong_start["scenarios"][0]["external_expenses"]["covered_from_ms"] = json!(BASE + HOUR);
    cases.push(wrong_start);
    let mut outside_coverage = original.clone();
    outside_coverage["scenarios"][0]["external_expenses"]["covered_through_exclusive_ms"] =
        json!(BASE + HOUR);
    cases.push(outside_coverage);
    for input in cases {
        let output = report_fx(&journal, &input);
        assert!(!output.status.success(), "{input}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn rub_weekly_target_distinguishes_fx_gain_from_flat_usdt() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336 + 1, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["sell"] = json!({"kind":"fixed","quote":fx_quote(BASE,"105","0","0")});
    let result = report_fx(&journal, &input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["weeks"][0]["f1"]["return_fraction"]["minimum"], "0.05");
    assert_eq!(s["weeks"][0]["f1"]["status"], "at_or_above_target");
    assert_eq!(s["weeks"][1]["f1"]["return_fraction"]["maximum"], "0");
    assert_eq!(s["weeks"][2]["f1"]["status"], "partial");
    assert_eq!(s["f1"]["full_weeks"], 2);
    assert_eq!(s["f1"]["at_or_above_target"], 1);
    assert_eq!(s["f1"]["below_target"], 1);
    assert_eq!(s["f1"]["statistics"]["success_fraction"]["minimum"], "0.5");
    assert_eq!(s["f2"]["target_status"], "not_met_in_scenario");
    assert_eq!(s["f1"]["remaining_to_500000_rub"]["minimum"], "489500");
    assert_eq!(r["f1"]["at_or_above_target"], 0);
    assert_eq!(s["current"]["f1"]["fx_effect_rub"]["minimum"], "500");
    assert!(r["current_rub"].is_null());
}

#[test]
fn rub_weekly_gap_cannot_be_filled_with_a_known_fx_quote() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, Some(40));
    let input = expense_input(&journal);
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert!(s["weeks"][0]["f1"]["return_fraction"].is_null());
    assert_eq!(s["weeks"][0]["f1"]["unknown"], "usdt_week_return_unknown");
    assert_eq!(s["f1"]["statistics"]["unknown_weeks"], 1);
    assert_eq!(s["f1"]["statistics"]["success_fraction"]["minimum"], "0");
    assert_eq!(s["f1"]["statistics"]["success_fraction"]["maximum"], "1");
    assert_eq!(s["f1"]["target_status"], "unknown");
}

#[test]
fn rub_known_failure_survives_unknown_later_fx_and_expenses() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 336, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["sell"] =
        json!({"kind":"at_boundaries","quotes":[fx_quote(BASE + WEEK, "100","0","0")]});
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["weeks"][0]["f1"]["return_fraction"]["minimum"], "0");
    assert!(s["weeks"][1]["f1"]["return_fraction"].is_null());
    assert_eq!(s["f1"]["target_status"], "not_met_in_scenario");
    assert_eq!(s["f1"]["statistics"]["unknown_weeks"], 1);
    assert_eq!(s["f1"]["statistics"]["success_fraction"]["maximum"], "0.5");
    assert!(s["f1"]["statistics"]["geometric_mean"].is_null());
    assert!(s["f1"]["remaining_to_500000_rub"].is_null());
    input["scenarios"][0]["sell"] = json!({"kind":"fixed","quote":fx_quote(BASE,"100","0","0")});
    input["scenarios"][0]["external_expenses"] = Value::Null;
    let output = report_fx(&journal, &input);
    assert!(output.status.success());
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["f1"]["target_status"], "unknown");
    assert_eq!(s["f1"]["statistics"]["unknown_weeks"], 2);
    assert_eq!(s["weeks"][0]["f1"]["unknown"], "expenses_not_registered");
    assert!(s["f1"]["remaining_to_500000_rub"].is_null());
}

#[test]
fn rub_partial_and_prestart_periods_never_enter_full_week_statistics() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 337, None, false, BASE - WEEK - HOUR);
    let input = expense_input(&journal);
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["f1"]["before_start_full_weeks"], 1);
    assert_eq!(s["f1"]["full_weeks"], 1);
    assert_eq!(s["f1"]["partial"], 2);
    assert_eq!(s["f1"]["statistics"]["full_weeks"], 1);
    assert_eq!(s["f1"]["statistics"]["known_weeks"], 1);
    assert_eq!(s["weeks"][0]["f1"]["status"], "partial");
    assert_eq!(s["weeks"][0]["f1"]["return_fraction"]["minimum"], "0");
    assert_eq!(s["weeks"][2]["f2"]["status"], "partial");
}

#[test]
fn rub_terminal_net_loss_is_visible_and_not_compounded_as_a_gain() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 168, None);
    for (amount, fraction, remaining, cumulative) in [
        (
            "10000",
            "-1",
            "500000",
            json!({"minimum":"-1","maximum":"-1"}),
        ),
        ("11000", "-1.1", "501000", Value::Null),
    ] {
        let mut input = expense_input(&journal);
        input["scenarios"][0]["external_expenses"]["entries"] =
            json!([expense("terminal", BASE, BASE, amount)]);
        let output = report_fx(&journal, &input);
        assert!(output.status.success());
        let r: Value = serde_json::from_slice(&output.stdout).unwrap();
        let s = &r["rub_scenarios"][0];
        let f1 = &s["f1"];
        assert_eq!(s["weeks"][0]["f1"]["return_fraction"]["minimum"], fraction);
        assert_eq!(s["f1_exhaustion"]["definite_at_ms"], BASE + WEEK);
        assert_eq!(f1["target_status"], "not_met_in_scenario");
        assert_eq!(f1["statistics"]["known_weeks"], 1);
        assert_eq!(f1["statistics"]["minimum_return"]["minimum"], fraction);
        assert_eq!(f1["statistics"]["success_fraction"]["maximum"], "0");
        assert_eq!(f1["remaining_to_500000_rub"]["maximum"], remaining);
        assert_eq!(f1["statistics"]["cumulative_return"], cumulative);
        if amount == "11000" {
            assert!(f1["statistics"]["geometric_mean"].is_null());
            assert_eq!(
                f1["statistics"]["return_statistics_unknown"],
                "negative_compounding_factor"
            );
        }
    }
}

#[test]
fn rub_single_full_week_can_meet_target_without_proving_real_returns() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture(root.path(), 169, None);
    let mut input = expense_input(&journal);
    input["scenarios"][0]["sell"] = json!({"kind":"fixed","quote":fx_quote(BASE,"105","0","0")});
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["f1"]["target_status"], "met_in_scenario");
    assert_eq!(s["f1"]["statistics"]["geometric_mean"]["minimum"], "0.05");
    assert_eq!(s["f1"]["partial"], 1);
    assert_eq!(s["actual_fx_verified"], false);
    assert_eq!(s["confirmation_eligible"], false);
    assert_eq!(s["tax_status"], "before_tax");
    assert!(r["current_rub"].is_null());
}

#[test]
fn rub_negative_short_week_uses_recorded_equity_not_another_trade() {
    let root = tempfile::tempdir().unwrap();
    let journal = fixture_with(root.path(), 168, None, true, BASE);
    let input = expense_input(&journal);
    let result = report_fx(&journal, &input);
    assert!(result.status.success());
    let r: Value = serde_json::from_slice(&result.stdout).unwrap();
    let s = &r["rub_scenarios"][0];
    assert_eq!(s["weeks"][0]["f1"]["status"], "negative");
    assert_eq!(
        s["weeks"][0]["f1"]["return_fraction"],
        r["weeks"][0]["f1"]["return_fraction"]
    );
    assert_eq!(s["f1"]["negative"], 1);
    assert_eq!(s["f1"]["target_status"], "not_met_in_scenario");
    assert_eq!(r["journal"]["summary"]["position_unresolved"], true);
}
