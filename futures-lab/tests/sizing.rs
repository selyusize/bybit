use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output};

const FIXTURE: &str = include_str!("fixtures/f1-sizing.json");

fn run(input: &str) -> Output {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(input.as_bytes()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_futures-lab"))
        .arg("sizing")
        .arg(file.path())
        .output()
        .unwrap()
}

fn report(input: &Value) -> Value {
    let result = run(&input.to_string());
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn row<'a>(report: &'a Value, capital: &str, rate: &str) -> &'a Value {
    report["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["capital_rub"] == capital && row["rub_per_usdt"] == rate)
        .unwrap()
}

fn instrument<'a>(row: &'a Value, symbol: &str) -> &'a Value {
    row["instruments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["symbol"] == symbol)
        .unwrap()
}

fn decimal(value: &Value) -> rust_decimal::Decimal {
    value.as_str().unwrap().parse().unwrap()
}

#[test]
fn minimum_lot_can_exceed_budget() {
    let result = report(&fixture());
    assert_eq!(result["kind"], "sizing_scenario_only");
    assert_eq!(result["loss_fraction"], "0.0117");
    let case = row(&result, "10000", "100");
    assert_eq!(decimal(&case["balance_usdt"]), decimal(&json!("100")));
    assert_eq!(decimal(&case["risk_budget_usdt"]), decimal(&json!("0.25")));
    assert_eq!(case["candidate_count"], 1);
    let btc = instrument(case, "BTCUSDT");
    assert_eq!(decimal(&btc["candidate_qty"]), decimal(&json!("0")));
    assert_eq!(
        decimal(&btc["required_capital_usdt"]),
        decimal(&json!("239.832684"))
    );
    assert!(
        btc["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("below_min_qty"))
    );
    let eth = instrument(case, "ETHUSDT");
    assert_eq!(decimal(&eth["candidate_qty"]), decimal(&json!("0.01")));
    assert_eq!(
        decimal(&eth["required_capital_usdt"]),
        decimal(&json!("76.877892"))
    );
    assert_eq!(eth["status"], "candidate_before_margin");
    assert_eq!(row(&result, "1000", "100")["candidate_count"], 0);
}

fn small() -> Value {
    json!({
        "capitals_rub":["3.99","4","8"],
        "rates_rub_per_usdt":["1"],
        "conversion":{"fixed_fee_rub":"0","variable_fee_fraction":"0"},
        "loss":{"stop_fraction":"0.01","round_trip_fee_fraction":"0","other_cost_fraction":"0","funding_reserve_fraction":"0"},
        "instruments":[{"symbol":"BTCUSDT","mark_price":"10","min_qty":"0.1","qty_step":"0.1","min_notional":"1","max_market_qty":"10"}]
    })
}

#[test]
fn exact_step_boundary_and_independent_minimum_notional() {
    let mut scene = small();
    let result = report(&scene);
    let below = instrument(row(&result, "3.99", "1"), "BTCUSDT");
    let exact = instrument(row(&result, "4", "1"), "BTCUSDT");
    assert_eq!(decimal(&below["rounded_qty"]), decimal(&json!("0")));
    assert_eq!(decimal(&exact["candidate_qty"]), decimal(&json!("0.1")));
    assert_eq!(
        decimal(&exact["rounded_estimated_loss_usdt"]),
        decimal(&json!("0.01"))
    );
    scene["instruments"][0]["min_notional"] = json!("1.5");
    let result = report(&scene);
    let below = instrument(row(&result, "4", "1"), "BTCUSDT");
    assert_eq!(decimal(&below["rounded_qty"]), decimal(&json!("0.1")));
    assert_eq!(decimal(&below["candidate_qty"]), decimal(&json!("0")));
    assert_eq!(below["reasons"], json!(["below_min_notional"]));
    assert_eq!(
        decimal(&below["minimum_required_qty"]),
        decimal(&json!("0.2"))
    );
    assert_eq!(
        decimal(&below["required_capital_usdt"]),
        decimal(&json!("8"))
    );
    assert_eq!(
        decimal(&instrument(row(&result, "8", "1"), "BTCUSDT")["candidate_qty"]),
        decimal(&json!("0.2"))
    );
}

#[test]
fn conversion_costs_and_required_rubles_include_both_fees() {
    let mut scene = fixture();
    scene["conversion"] = json!({"fixed_fee_rub":"100","variable_fee_fraction":"0.01"});
    let result = report(&scene);
    let case = row(&result, "10000", "100");
    assert_eq!(
        decimal(&case["modeled_conversion_cost_rub"]),
        decimal(&json!("200"))
    );
    assert_eq!(decimal(&case["net_rub"]), decimal(&json!("9800")));
    assert_eq!(decimal(&case["balance_usdt"]), decimal(&json!("98")));
    let eth = instrument(case, "ETHUSDT");
    assert_eq!(
        decimal(&eth["required_capital_rub"]),
        decimal(&json!("7866.46"))
    );
    scene["capitals_rub"] = json!(["7866.45", "7866.46"]);
    let result = report(&scene);
    assert_eq!(row(&result, "7866.45", "100")["candidate_count"], 0);
    assert_eq!(row(&result, "7866.46", "100")["candidate_count"], 1);
}

#[test]
fn conversion_never_rounds_balance_up_and_fee_can_exhaust_capital() {
    let mut scene = small();
    scene["capitals_rub"] = json!(["1"]);
    scene["rates_rub_per_usdt"] = json!(["3"]);
    let result = report(&scene);
    assert_eq!(
        decimal(&row(&result, "1", "3")["balance_usdt"]),
        decimal(&json!("0.33333333"))
    );
    scene["conversion"]["fixed_fee_rub"] = json!("2");
    let result = report(&scene);
    let case = row(&result, "1", "3");
    assert_eq!(decimal(&case["balance_usdt"]), decimal(&json!("0")));
    assert_eq!(case["candidate_count"], 0);
    assert!(
        instrument(case, "BTCUSDT")["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("no_balance"))
    );
}

#[test]
fn notional_and_market_quantity_cap_are_not_leverage_workarounds() {
    let mut scene = small();
    scene["capitals_rub"] = json!(["10"]);
    scene["loss"]["stop_fraction"] = json!("0.0001");
    let result = report(&scene);
    let case = instrument(row(&result, "10", "1"), "BTCUSDT");
    assert_eq!(decimal(&case["candidate_qty"]), decimal(&json!("1")));
    assert_eq!(decimal(&case["rounded_notional"]), decimal(&json!("10")));
    scene["instruments"][0]["max_market_qty"] = json!("0.5");
    let result = report(&scene);
    assert_eq!(
        decimal(&instrument(row(&result, "10", "1"), "BTCUSDT")["candidate_qty"]),
        decimal(&json!("0.5"))
    );
}

#[test]
fn impossible_minimum_under_market_maximum_is_explicit() {
    let mut scene = small();
    scene["instruments"][0]["min_notional"] = json!("2");
    scene["instruments"][0]["max_market_qty"] = json!("0.1");
    let result = report(&scene);
    let case = instrument(row(&result, "8", "1"), "BTCUSDT");
    assert_eq!(case["status"], "skipped");
    assert!(case["required_capital_usdt"].is_null());
    assert!(case["required_capital_rub"].is_null());
    assert!(
        case["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("minimum_exceeds_market_maximum"))
    );
}

#[test]
fn grid_order_is_deterministic_and_does_not_select_an_instrument() {
    let scene = fixture();
    let result = report(&scene);
    assert_eq!(result["scenarios"].as_array().unwrap().len(), 9);
    assert!(result.get("selected_instrument").is_none());
    assert!(result.get("verdict").is_none());
    let mut shuffled = scene;
    shuffled["capitals_rub"].as_array_mut().unwrap().reverse();
    shuffled["rates_rub_per_usdt"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(report(&shuffled), result);
}

#[test]
fn grid_matches_independent_enumeration() {
    use rust_decimal::Decimal;
    let mut scene = small();
    scene["capitals_rub"] = json!(["1", "3.99", "4", "7.99", "8", "40"]);
    scene["rates_rub_per_usdt"] = json!(["1", "2"]);
    scene["instruments"][0]["max_market_qty"] = json!("0.7");
    scene["instruments"][0]["min_notional"] = json!("1.5");
    let result = report(&scene);
    for case in result["scenarios"].as_array().unwrap() {
        let balance = decimal(&case["balance_usdt"]);
        let budget = decimal(&case["risk_budget_usdt"]);
        let expected = (0..=7)
            .map(|step| Decimal::new(step, 1))
            .filter(|qty| {
                *qty * Decimal::from(10) <= balance
                    && *qty * Decimal::from(10) * Decimal::new(1, 2) <= budget
            })
            .max()
            .unwrap();
        let actual = instrument(case, "BTCUSDT");
        assert_eq!(decimal(&actual["rounded_qty"]), expected);
        let admitted = if expected >= Decimal::new(2, 1) {
            expected
        } else {
            Decimal::ZERO
        };
        assert_eq!(decimal(&actual["candidate_qty"]), admitted);
    }
}

#[test]
fn rejects_invalid_unknown_or_ambiguous_inputs() {
    for (field, invalid) in [
        ("capitals_rub", json!(["0"])),
        ("capitals_rub", json!(["1.001"])),
        ("capitals_rub", json!(["1", "1.00"])),
        ("capitals_rub", json!([100])),
        ("rates_rub_per_usdt", json!(["0"])),
        ("rates_rub_per_usdt", json!(["1", "1.00"])),
        ("risk_fraction", json!("0.1")),
    ] {
        let mut scene = small();
        scene[field] = invalid;
        let result = run(&scene.to_string());
        assert!(
            !result.status.success(),
            "{field}:{}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert!(result.stdout.is_empty());
    }
    for (section, field, invalid) in [
        ("loss", "stop_fraction", json!("0")),
        ("loss", "funding_reserve_fraction", json!("-0.0001")),
        ("loss", "other_cost_fraction", json!("1")),
        ("conversion", "variable_fee_fraction", json!("1")),
        ("conversion", "fixed_fee_rub", json!("-1")),
    ] {
        let mut scene = small();
        scene[section][field] = invalid;
        assert!(!run(&scene.to_string()).status.success());
    }
    for (field, invalid) in [
        ("symbol", "SOLUSDT"),
        ("mark_price", "0"),
        ("qty_step", "0.2"),
        ("min_notional", "0"),
        ("max_market_qty", "0.01"),
    ] {
        let mut scene = small();
        scene["instruments"][0][field] = json!(invalid);
        assert!(!run(&scene.to_string()).status.success(), "{field}");
    }
    let mut scene = small();
    let item = scene["instruments"][0].clone();
    scene["instruments"].as_array_mut().unwrap().push(item);
    assert!(!run(&scene.to_string()).status.success());
}

#[test]
fn bounded_input_and_duplicate_fields_are_rejected() {
    let oversized = " ".repeat(16385);
    assert!(!run(&oversized).status.success());
    let mut text = serde_json::to_string(&small()).unwrap();
    text = text.replace(
        "\"mark_price\":\"10\"",
        "\"mark_price\":\"10\",\"mark_price\":\"1\"",
    );
    assert!(!run(&text).status.success());
}
