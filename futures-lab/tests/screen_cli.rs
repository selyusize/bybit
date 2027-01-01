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
const BASE: u64 = 489_000 * HOUR;
const SNAPSHOT: u64 = BASE + 30 * HOUR;
const SIGNAL: u64 = BASE + 21 * HOUR;
const END: u64 = BASE + 26 * HOUR;

fn fixture(root: &Path) -> Value {
    fixture_with(root, false, SNAPSHOT, false)
}

fn fixture_with(root: &Path, changed_suffix: bool, receipt: u64, conflict: bool) -> Value {
    let partition = DatasetPartition::Preparation;
    fs::create_dir(root.join(partition.path_name())).unwrap();
    let mut records = Vec::new();
    for i in 0..26 {
        for mark in [false, true] {
            if i == 23 && !mark {
                continue;
            }
            let (o, h, l, c) = match (i, mark) {
                (20, _) => ("104", "105", "100", "104"),
                (21, _) => ("106", "107", "103", "106"),
                (22, true) => ("104", "114", "98", "104"),
                (24.., _) if changed_suffix => ("110", "112", "109", "110"),
                _ => ("100", "101", "99", "100"),
            };
            let start = BASE + i * HOUR;
            records.push(Ok(DatasetRecord {
                source_ref:format!("synthetic-{i}-{mark}"), source_sha256:"a".repeat(64),
                sequence: i+1, symbol:"ETHUSDT".into(),
                kind:if mark {DatasetRecordKind::MarkCandle}else{DatasetRecordKind::ContractCandle},
                start_ms:start,effective_at_ms:start+HOUR,available_at_ms:receipt.max(start+HOUR),
                payload:if mark {json!({"open":o,"high":h,"low":l,"close":c})}
                else {json!({"open":o,"high":h,"low":l,"close":c,"volume_base":"1","turnover_quote":"100"})},
            }));
        }
    }
    if conflict {
        let start = BASE + 22 * HOUR;
        records.push(Ok(DatasetRecord {
            source_ref: "conflicting-mark".into(),
            source_sha256: "b".repeat(64),
            sequence: 1,
            symbol: "ETHUSDT".into(),
            kind: DatasetRecordKind::MarkCandle,
            start_ms: start,
            effective_at_ms: start + HOUR,
            available_at_ms: receipt.max(start + HOUR),
            payload: json!({"open":"104","high":"115","low":"98","close":"104"}),
        }));
    }
    let pin = seal_dataset(
        root,
        DatasetSpec {
            partition,
            data_class: DatasetClass::PublicHistorical,
            availability_model: DatasetAvailability::RestReceipt,
            start_ms: BASE,
            end_exclusive_ms: END,
            exclusions: vec![],
        },
        records,
    )
    .unwrap();
    let mut scenario: Value =
        serde_json::from_str(include_str!("fixtures/f1-screen-template.json")).unwrap();
    scenario["dataset"] = serde_json::to_value(pin).unwrap();
    scenario
}

fn screen(root: &Path, scenario: &Path, journal: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .env_clear()
        .arg("screen")
        .arg(root)
        .arg(scenario)
        .arg(journal)
        .output()
        .unwrap()
}

fn verify(journal: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .env_clear()
        .arg("verify-screen")
        .arg(journal)
        .output()
        .unwrap()
}

#[test]
fn cli_screens_a_verified_pin_and_seals_deterministic_journal() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("scenario.json");
    let output = temp.path().join("first.ndjson");
    let second = temp.path().join("second.ndjson");
    fs::write(&input, serde_json::to_vec(&fixture(temp.path())).unwrap()).unwrap();
    let result = screen(temp.path(), &input, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(&output).unwrap();
    let rows: Vec<Value> = bytes
        .split(|&b| b == b'\n')
        .filter(|r| !r.is_empty())
        .map(|r| serde_json::from_slice(r).unwrap())
        .collect();
    assert_eq!(rows.first().unwrap()["kind"], "header");
    assert_eq!(rows.last().unwrap()["kind"], "seal");
    assert_eq!(rows.len(), 29);
    let observations: Vec<_> = rows.iter().filter(|r| r["kind"] == "observation").collect();
    assert_eq!(observations.len(), 26);
    assert_eq!(observations[20]["report"]["pending"], true);
    let resolution = rows.iter().find(|r| r["kind"] == "resolution").unwrap();
    assert_eq!(
        resolution["report"]["position"]["first_fill_effective_ms"],
        SIGNAL + 400
    );
    assert_eq!(
        observations[23]["report"]["candidate"]["contract_unknown"],
        "missing_from_snapshot"
    );
    assert_eq!(
        observations[22]["report"]["outcome"]["f2"]["paths"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(observations[25]["report"]["position_unresolved"], true);
    assert_eq!(
        rows.last().unwrap()["summary"]["confirmation_eligible"],
        false
    );
    assert_eq!(rows.last().unwrap()["summary"]["position_unresolved"], true);
    assert!(verify(&output).status.success());
    assert!(screen(temp.path(), &input, &second).status.success());
    assert_eq!(fs::read(&second).unwrap(), bytes);
    assert!(!screen(temp.path(), &input, &output).status.success());
    assert_eq!(fs::read(&output).unwrap(), bytes);
}

fn save_and_screen(root: &Path, scenario: &Value, journal: &Path) -> Output {
    let path = root.join("scenario.json");
    fs::write(&path, serde_json::to_vec(scenario).unwrap()).unwrap();
    screen(root, &path, journal)
}

#[test]
fn journal_detects_truncation_modified_rows_footer_and_trailing_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let scenario = fixture(temp.path());
    let path = temp.path().join("journal.ndjson");
    let result = save_and_screen(temp.path(), &scenario, &path);
    assert!(result.status.success());
    assert_eq!(verify(&path).stdout, result.stdout);
    let bytes = fs::read(&path).unwrap();
    let mut lines: Vec<Vec<u8>> = bytes
        .split_inclusive(|&b| b == b'\n')
        .map(|l| l.to_vec())
        .collect();
    let bad = temp.path().join("bad.ndjson");
    fs::write(&bad, &bytes[..bytes.len() - 1]).unwrap();
    assert!(!verify(&bad).status.success());
    fs::write(&bad, [bytes.clone(), b"\n".to_vec()].concat()).unwrap();
    assert!(!verify(&bad).status.success());
    let mut row: Value = serde_json::from_slice(&lines[2]).unwrap();
    row["report"]["candidate"]["row"]["contract"]["close"] = json!("44");
    let mut changed = serde_json::to_vec(&row).unwrap();
    changed.push(b'\n');
    let original = std::mem::replace(&mut lines[2], changed);
    fs::write(&bad, lines.concat()).unwrap();
    assert!(!verify(&bad).status.success());
    lines[2] = original;
    let last = lines.len() - 1;
    let mut seal: Value = serde_json::from_slice(&lines[last]).unwrap();
    seal["summary"]["confirmation_eligible"] = json!(true);
    lines[last] = serde_json::to_vec(&seal).unwrap();
    lines[last].push(b'\n');
    fs::write(&bad, lines.concat()).unwrap();
    assert!(!verify(&bad).status.success());
}

#[test]
fn cli_rejects_bad_pin_sealed_control_and_invalid_scenario_without_publishing() {
    let temp = tempfile::tempdir().unwrap();
    let scenario = fixture(temp.path());
    let path = temp.path().join("journal.ndjson");
    for variant in ["sealed", "pin", "decimal", "unknown", "terms", "clock"] {
        let mut bad = scenario.clone();
        match variant {
            "sealed" => bad["dataset"]["partition"] = json!("sealed_control"),
            "pin" => bad["dataset"]["manifest_sha256"] = json!("f".repeat(64)),
            "decimal" => bad["account"]["initial_balance"] = json!(100.0),
            "unknown" => bad["mode"]["funding_clock"]["unexpected"] = json!(true),
            "terms" => {
                let item = bad["fees"][0].clone();
                bad["fees"].as_array_mut().unwrap().push(item);
            }
            "clock" => bad["request"]["clock"]["registered_at_ms"] = json!(SNAPSHOT + 1000),
            _ => unreachable!(),
        }
        let result = save_and_screen(temp.path(), &bad, &path);
        assert!(!result.status.success(), "{variant}");
        assert!(!path.exists());
        assert!(!fs::read_dir(temp.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".screen-pending-")
        }));
    }
}

#[test]
fn cli_does_not_resolve_a_last_candidate_after_cutoff() {
    let temp = tempfile::tempdir().unwrap();
    let cutoff = SIGNAL + 150;
    let mut scenario = fixture_with(temp.path(), false, cutoff, false);
    scenario["request"]["end_exclusive_ms"] = json!(SIGNAL);
    scenario["request"]["run_as_of_ms"] = json!(cutoff);
    scenario["request"]["clock"]["archive_as_of_ms"] = json!(cutoff);
    scenario["request"]["clock"]["registered_at_ms"] = json!(cutoff);
    for target in ["entry_scenario", "account"] {
        scenario[target]["registered_at_ms"] = json!(cutoff);
    }
    for target in ["funding_clock", "exit_scenario", "financial_scenario"] {
        scenario["mode"][target]["registered_at_ms"] = json!(cutoff);
    }
    let path = temp.path().join("pending.ndjson");
    let result = save_and_screen(temp.path(), &scenario, &path);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let seal: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(seal["summary"]["observations"], 21);
    assert_eq!(seal["summary"]["resolutions"], 0);
    assert_eq!(seal["summary"]["entry_pending_at_end"], true);
    assert_eq!(seal["summary"]["position_unresolved"], false);
    assert!(verify(&path).status.success());
}

#[test]
fn future_archive_suffix_cannot_change_earlier_journal_rows() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let a = fixture_with(first.path(), false, SNAPSHOT, false);
    let b = fixture_with(second.path(), true, SNAPSHOT, false);
    assert_ne!(a["dataset"], b["dataset"]);
    let ap = first.path().join("journal.ndjson");
    let bp = second.path().join("journal.ndjson");
    assert!(save_and_screen(first.path(), &a, &ap).status.success());
    assert!(save_and_screen(second.path(), &b, &bp).status.success());
    let ab = fs::read(ap).unwrap();
    let bb = fs::read(bp).unwrap();
    // Header identifies a different pin. Observations and resolution through hour 23 coincide.
    let ar: Vec<_> = ab.split_inclusive(|&byte| byte == b'\n').collect();
    let br: Vec<_> = bb.split_inclusive(|&byte| byte == b'\n').collect();
    assert_ne!(ar[0], br[0]);
    assert_eq!(ar[1..26], br[1..26]);
    assert_ne!(ar[26], br[26]);
}

#[test]
fn missing_spec_is_unknown_not_an_open_position() {
    let temp = tempfile::tempdir().unwrap();
    let mut scenario = fixture(temp.path());
    scenario["spec"] = Value::Null;
    let path = temp.path().join("unknown.ndjson");
    let result = save_and_screen(temp.path(), &scenario, &path);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let seal: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(seal["summary"]["conditional_openings"], 0);
    assert_eq!(seal["summary"]["observations"], 26);
    assert_eq!(seal["summary"]["position_unresolved"], false);
    let rows = fs::read_to_string(&path).unwrap();
    assert!(rows.contains("\"disposition\":\"unknown\""));
    assert!(verify(&path).status.success());
}

#[test]
fn broken_dataset_manifest_and_mid_run_candle_conflict_never_publish() {
    let temp = tempfile::tempdir().unwrap();
    let scenario = fixture(temp.path());
    let hash = scenario["dataset"]["manifest_sha256"].as_str().unwrap();
    let manifest = temp
        .path()
        .join("preparation")
        .join(hash)
        .join("manifest.json");
    let mut original = fs::read(&manifest).unwrap();
    original.push(b'\n');
    fs::write(manifest, original).unwrap();
    let path = temp.path().join("bad.ndjson");
    assert!(
        !save_and_screen(temp.path(), &scenario, &path)
            .status
            .success()
    );
    assert!(!path.exists());
    let conflict = tempfile::tempdir().unwrap();
    let scenario = fixture_with(conflict.path(), false, SNAPSHOT, true);
    let path = conflict.path().join("conflict.ndjson");
    assert!(
        !save_and_screen(conflict.path(), &scenario, &path)
            .status
            .success()
    );
    assert!(!path.exists());
    assert!(!fs::read_dir(conflict.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".screen-pending-")
    }));
}

#[test]
fn verifier_rejects_reordered_rows_even_with_a_recomputed_digest() {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let scenario = fixture(temp.path());
    let path = temp.path().join("journal.ndjson");
    assert!(
        save_and_screen(temp.path(), &scenario, &path)
            .status
            .success()
    );
    let bytes = fs::read(&path).unwrap();
    let mut rows: Vec<_> = bytes
        .split_inclusive(|&byte| byte == b'\n')
        .map(|r| r.to_vec())
        .collect();
    let footer = rows.pop().unwrap();
    rows.swap(1, 2);
    let prefix = rows.concat();
    let mut seal: Value = serde_json::from_slice(&footer).unwrap();
    seal["prefix_sha256"] = json!(hex::encode(Sha256::digest(&prefix)));
    let mut rewritten = prefix;
    rewritten.extend(serde_json::to_vec(&seal).unwrap());
    rewritten.push(b'\n');
    let bad = temp.path().join("reordered.ndjson");
    fs::write(&bad, rewritten).unwrap();
    assert!(!verify(&bad).status.success());
}

#[test]
fn report_keeps_first_conditional_outcome_paths_separate_from_equity() {
    let temp = tempfile::tempdir().unwrap();
    let scenario = fixture(temp.path());
    let path = temp.path().join("journal.ndjson");
    assert!(
        save_and_screen(temp.path(), &scenario, &path)
            .status
            .success()
    );
    let rows: Vec<Value> = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let outcome = &rows[rows.len() - 2]["report"]["outcome"];
    let output = Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .env_clear()
        .arg("report")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        r["current_usdt"]["f2"]["conditional_outcome"]["paths"],
        outcome["f2"]["paths"]
    );
    assert_eq!(
        r["current_usdt"]["f2"]["conditional_outcome"]["paths"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        r["current_usdt"]["f2"]["conditional_outcome"]["known_funding"],
        outcome["f2"]["known_funding"]
    );
    assert!(r["current_usdt"]["f2"]["equity"].is_null());
    assert!(r["current_usdt"]["f2"]["components"].is_null());
}
