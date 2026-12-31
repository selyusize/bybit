use std::process::Command;

const GOAL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/f1-goal.json");

#[test]
fn five_percent_is_a_report_metric() {
    let output = Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .args(["goal", GOAL])
        .output()
        .unwrap();
    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["kind"], "scenario_only");
    assert_eq!(json["initial_rub"], "10000");
    assert_eq!(json["weekly_return_percent"], "5");
    assert_eq!(json["weeks"], 52);
    assert_eq!(json["ending_rub"], "126428.08");
}

#[test]
fn private_mode_is_rejected() {
    for mode in ["private", "trade", "mainnet", "order", "paper", "unknown"] {
        let output = Command::new(env!("CARGO_BIN_EXE_futures-lab"))
            .args([mode, GOAL])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{mode}");
        assert!(output.stdout.is_empty(), "{mode}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("goal"));
    }
}

fn run_goal(input: &str) -> std::process::Output {
    use std::io::Write;
    let mut scene = tempfile::NamedTempFile::new().unwrap();
    scene.write_all(input.as_bytes()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .arg("goal")
        .arg(scene.path())
        .output()
        .unwrap()
}

#[test]
fn rounding_is_only_at_the_end() {
    let output = run_goal(r#"{"initial_rub":"0.10","weekly_return_percent":"5","weeks":2}"#);
    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ending_rub"], "0.11");

    let output = run_goal(r#"{"initial_rub":"10000","weekly_return_percent":"5","weeks":44}"#);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ending_rub"], "85571.50");
}

#[test]
fn flat_loss_and_no_weeks_are_distinct_scenarios() {
    for (rate, weeks, expected) in [
        ("0", 52, "10000.00"),
        ("-20", 2, "6400.00"),
        ("-100", 1, "0.00"),
        ("5", 0, "10000.00"),
    ] {
        let input = format!(
            r#"{{"initial_rub":"10000","weekly_return_percent":"{rate}","weeks":{weeks}}}"#
        );
        let output = run_goal(&input);
        assert!(output.status.success());
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json["ending_rub"], expected);
        assert_eq!(json["weeks"], weeks);
    }
}

#[test]
fn invalid_inputs_fail_without_a_partial_report() {
    for input in [
        r#"{"initial_rub":"0","weekly_return_percent":"5","weeks":52}"#,
        r#"{"initial_rub":"-1","weekly_return_percent":"5","weeks":52}"#,
        r#"{"initial_rub":"0.001","weekly_return_percent":"5","weeks":52}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"-100.1","weeks":52}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"0.0000001","weeks":52}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"5","weeks":53}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"5","weeks":-1}"#,
        r#"{"initial_rub":10000,"weekly_return_percent":"5","weeks":52}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"5","weeks":52,"mode":"private"}"#,
        r#"{"initial_rub":"10000","weekly_return_percent":"5"}"#,
        r#"{"initial_rub":"10000","initial_rub":"20","weekly_return_percent":"5","weeks":52}"#,
        r#"{"initial_rub":"79228162514264337593543950335","weekly_return_percent":"5","weeks":52}"#,
        r#"{}"#,
    ] {
        let output = run_goal(input);
        assert!(!output.status.success(), "{input}");
        assert!(output.stdout.is_empty(), "{input}");
        assert!(!output.stderr.is_empty(), "{input}");
    }
    let output = run_goal(&" ".repeat(4097));
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn invalid_invocations_never_open_a_scenario() {
    for args in [vec![], vec!["goal"], vec!["goal", GOAL, "private"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_futures-lab"))
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let missing = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .arg("goal")
        .arg(missing.path().join("not-present.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("прочитать"));
}
