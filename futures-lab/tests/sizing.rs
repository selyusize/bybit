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

mod lot_cost_cases {
    use futures_lab::{
        BookEvidence, BookLevel, CostProfile, EvidenceKind, FeeRates, FundingBasis,
        FundingEstimate, FundingInterval, InstrumentSpec, LotCostRequest, PositionSide,
        PriceEvidence, Stamp, TermVersion, TradingTerms, assess_lot_cost,
    };
    use rust_decimal::Decimal;

    const AT: u64 = 1_798_000_000_000;

    fn d(value: &str) -> Decimal {
        value.parse().unwrap()
    }

    fn spec() -> InstrumentSpec {
        InstrumentSpec {
            symbol: "ETHUSDT".into(),
            contract_type: "LinearPerpetual".into(),
            status: "Trading".into(),
            quote_coin: "USDT".into(),
            settle_coin: "USDT".into(),
            launch_time_ms: AT - 100_000,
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

    fn terms() -> TradingTerms {
        let mut terms = TradingTerms::new("ETHUSDT").unwrap();
        terms
            .append_fee(TermVersion {
                revision: 1,
                effective_from_ms: AT - 31 * 86_400_000,
                effective_until_ms: AT + 1000,
                available_at_ms: AT - 31 * 86_400_000,
                source_ref: "synthetic-fee".into(),
                evidence: EvidenceKind::Scenario,
                value: FeeRates {
                    maker_rate: Decimal::ZERO,
                    taker_rate: d("0.00055"),
                },
            })
            .unwrap();
        terms
            .append_interval(TermVersion {
                revision: 1,
                effective_from_ms: AT - 31 * 86_400_000,
                effective_until_ms: AT + 1000,
                available_at_ms: AT - 31 * 86_400_000,
                source_ref: "synthetic-interval".into(),
                evidence: EvidenceKind::Scenario,
                value: FundingInterval {
                    minutes: 480,
                    anchor_ms: 28_800_000,
                },
            })
            .unwrap();
        terms
    }

    fn stamp() -> Stamp {
        Stamp {
            effective_at_ms: AT,
            available_at_ms: AT,
            raw_sha256: "a".repeat(64),
            receipt: "spec".into(),
        }
    }

    fn estimate() -> FundingEstimate {
        let step = 28_800_000;
        FundingEstimate {
            symbol: "ETHUSDT".into(),
            settlement_ms: AT.div_ceil(step) * step,
            estimated_rate: d("-0.0001"),
            available_at_ms: AT,
            receipt: "funding".into(),
        }
    }

    fn level(price: &str, quantity: &str) -> BookLevel {
        BookLevel {
            price: d(price),
            quantity: d(quantity),
        }
    }

    fn request<'a>(
        spec: &'a InstrumentSpec,
        stamp: &'a Stamp,
        terms: &'a TradingTerms,
        estimate: &'a FundingEstimate,
        bids: &'a [BookLevel],
        asks: &'a [BookLevel],
    ) -> LotCostRequest<'a> {
        LotCostRequest {
            spec,
            spec_stamp: stamp,
            terms,
            side: PositionSide::Long,
            quantity: d("1"),
            reference_price: d("100"),
            stop_price: d("96"),
            mark: PriceEvidence {
                symbol: "ETHUSDT",
                price: d("99.98"),
                effective_at_ms: AT,
                available_at_ms: AT,
                receipt: "mark",
            },
            book: BookEvidence {
                symbol: "ETHUSDT",
                effective_at_ms: AT,
                available_at_ms: AT,
                receipt: "book",
                bids,
                asks,
            },
            estimate,
            funding_basis: FundingBasis::SpecificationBound,
            profile: CostProfile::Baseline,
            as_of_ms: AT,
            max_quote_age_ms: 500,
            max_spec_age_ms: 60_000,
            max_funding_age_ms: 60_000,
        }
    }

    #[test]
    fn higher_leverage_does_not_reduce_loss_per_lot() {
        let spec = spec();
        let stamp = stamp();
        let terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let r = assess_lot_cost(request(&spec, &stamp, &terms, &estimate, &bids, &asks)).unwrap();
        assert_eq!(r.entry_bad, Some(d("100.05")));
        assert_eq!(r.exit_bad, Some(d("95.94")));
        assert_eq!(r.price_loss, Some(d("4.11")));
        assert_eq!(r.fee_open, Some(d("0.0550275")));
        assert_eq!(r.fee_close, Some(d("0.052767")));
        assert_eq!(r.funding_rate_abs, d("0.001"));
        assert_eq!(r.funding_settlements, 21);
        assert!(r.funding_assumed_schedule);
        assert!(r.fee_assumed_schedule);
        assert_eq!(r.funding_history_sha256, None);
        assert_eq!(r.funding_reserve, Some(d("2.10105")));
        assert_eq!(r.total_loss, Some(d("6.3188445")));
        use futures_lab::{
            LedgerMark, LedgerView, MarginMode, MarginRequest, RiskSchedule, RiskTier,
            assess_margin,
        };
        let mut terms = terms;
        terms
            .append_tier(TermVersion {
                revision: 1,
                effective_from_ms: AT - 1000,
                effective_until_ms: AT + 1000,
                available_at_ms: AT - 1000,
                source_ref: "synthetic-tier".into(),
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
        let entry = r.entry_notional.unwrap();
        let mut margins = Vec::new();
        for leverage in [d("1"), d("10"), d("50")] {
            let collateral = entry / leverage;
            let reserve = (entry - collateral) * d("0.00055");
            let view = LedgerView {
                wallet_balance: d("1000"),
                realized_pnl: Decimal::ZERO,
                fees_paid: Decimal::ZERO,
                collateral,
                close_reserve: reserve,
                free_balance: d("1000") - collateral - reserve,
                open_quantity: d("1"),
                open_entry_notional: entry,
                unrealized_pnl: None,
                mark_equity: None,
                position_epoch: Some(1),
                side: Some(PositionSide::Long),
                opening: false,
                mark: Some(LedgerMark {
                    price: d("99.98"),
                    effective_at_ms: AT,
                    available_at_ms: AT,
                }),
                funding_net: Decimal::ZERO,
            };
            let margin = assess_margin(MarginRequest {
                mode: MarginMode::IsolatedUta20250902,
                symbol: "ETHUSDT",
                view: &view,
                terms: &terms,
                leverage,
                tick_size: spec.tick_size,
                last_price: None,
                as_of_ms: AT,
                max_mark_age_ms: 500,
            })
            .unwrap();
            margins.push(margin.initial_margin);
            assert_eq!(
                assess_lot_cost(request(&spec, &stamp, &terms, &estimate, &bids, &asks))
                    .unwrap()
                    .total_loss,
                r.total_loss
            );
        }
        assert_eq!(margins, vec![d("100.05"), d("10.005"), d("2.001")]);
    }
    #[test]
    fn f1_grid_exact_budget_and_independent_enumeration() {
        use futures_lab::{F1SizingRequest, GridReason, assess_f1_size};
        let spec = spec();
        let stamp = stamp();
        let terms = grid_terms("100000");
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let lot = request(&spec, &stamp, &terms, &estimate, &bids, &asks);
        let input = F1SizingRequest {
            lot,
            volatility: d("2"),
            conservative_equity: d("3000"),
            day_start_equity: d("2527.5378"),
            free_balance: d("3000"),
        };
        let report = assess_f1_size(input).unwrap();
        assert_eq!(report.loss_budget, d("6.3188445"));
        let selected = report.selected.as_ref().unwrap();
        assert_eq!(selected.cost.quantity, d("1"));
        assert_eq!(selected.cost.total_loss, Some(report.loss_budget));
        assert_eq!(selected.initial_margin, Some(d("100.05")));
        assert!(selected.reasons.is_empty());
        assert_eq!(
            report.next_rejected.as_ref().unwrap().cost.quantity,
            d("1.1")
        );
        assert!(
            report
                .next_rejected
                .as_ref()
                .unwrap()
                .reasons
                .contains(&GridReason::LossBudget)
        );
        let independent = (1..=20)
            .map(|i| d("0.1") * Decimal::from(i))
            .filter(|q| {
                let mut r = lot;
                r.quantity = *q;
                let c = assess_lot_cost(r).unwrap();
                c.reasons.is_empty()
                    && c.total_loss.unwrap() <= report.loss_budget
                    && c.entry_notional.unwrap() <= input.conservative_equity
                    && input.free_balance
                        - c.entry_notional.unwrap()
                        - c.fee_open.unwrap()
                        - c.fee_close.unwrap()
                        - c.funding_reserve.unwrap()
                        >= input.conservative_equity * d("0.2")
            })
            .max();
        assert_eq!(independent, Some(selected.cost.quantity));
        let zero = assess_f1_size(F1SizingRequest {
            day_start_equity: Decimal::ZERO,
            ..input
        })
        .unwrap();
        assert!(zero.selected.is_none());
        assert!(zero.minimum_probe.reasons.contains(&GridReason::LossBudget));
    }

    fn grid_terms(limit: &str) -> TradingTerms {
        use futures_lab::{RiskSchedule, RiskTier};
        let mut terms = terms();
        terms
            .append_tier(TermVersion {
                revision: 1,
                effective_from_ms: AT - 1000,
                effective_until_ms: AT + 1000,
                available_at_ms: AT - 1000,
                source_ref: "synthetic-tier".into(),
                evidence: EvidenceKind::Scenario,
                value: RiskSchedule {
                    tiers: vec![RiskTier {
                        id: 1,
                        symbol: "ETHUSDT".into(),
                        limit_notional: d(limit),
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
    }

    #[test]
    fn f1_grid_free_reserve_is_exact_and_minima_are_separate() {
        use futures_lab::{F1SizingRequest, GridReason, assess_f1_size};
        let mut spec = spec();
        spec.min_notional = d("10");
        let stamp = stamp();
        let terms = grid_terms("100000");
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let input = F1SizingRequest {
            lot: request(&spec, &stamp, &terms, &estimate, &bids, &asks),
            volatility: d("2"),
            conservative_equity: d("3000"),
            day_start_equity: d("3000"),
            free_balance: d("702.2588445"),
        };
        let report = assess_f1_size(input).unwrap();
        let selected = report.selected.unwrap();
        assert_eq!(selected.cost.quantity, d("1"));
        assert_eq!(selected.free_after_reservations, Some(d("600")));
        assert_eq!(selected.close_reserve, Some(d("0.052767")));
        assert_eq!(selected.entry_minimum_quantity, Some(d("0.1")));
        assert_eq!(selected.exit_minimum_quantity, Some(d("0.2")));
        assert!(report.minimum_probe.reasons.contains(&GridReason::LotCost));
        assert!(
            report
                .next_rejected
                .unwrap()
                .reasons
                .contains(&GridReason::FreeReserve)
        );
        let less = assess_f1_size(F1SizingRequest {
            free_balance: d("702.2588444"),
            ..input
        })
        .unwrap();
        assert_eq!(less.selected.unwrap().cost.quantity, d("0.9"));
        let empty = assess_f1_size(F1SizingRequest {
            free_balance: d("600"),
            ..input
        })
        .unwrap();
        assert!(empty.selected.is_none());
        assert_eq!(empty.upper_quantity, Decimal::ZERO);
    }

    #[test]
    fn f1_grid_short_requires_known_tier_and_strict_liquidation_buffer() {
        use futures_lab::{F1SizingRequest, GridReason, LiquidationBoundary, assess_f1_size};
        let spec = spec();
        let stamp = stamp();
        let terms = grid_terms("100");
        let estimate = estimate();
        let bids = [level("100", "2")];
        let asks = [level("100.03", "2")];
        let mut lot = request(&spec, &stamp, &terms, &estimate, &bids, &asks);
        lot.side = PositionSide::Short;
        lot.stop_price = d("104");
        lot.mark.price = d("100.02");
        let input = F1SizingRequest {
            lot,
            volatility: d("2"),
            conservative_equity: d("100000"),
            day_start_equity: d("100000"),
            free_balance: d("100000"),
        };
        let report = assess_f1_size(input).unwrap();
        let selected = report.selected.unwrap();
        assert_eq!(selected.cost.quantity, d("0.5"));
        assert_eq!(
            selected.current_margin.as_ref().unwrap().boundary,
            LiquidationBoundary::Positive {
                price: d("198.90"),
                tier_id: 1
            }
        );
        assert_eq!(selected.close_reserve, Some(d("0.0549725")));
        let rejected = report.next_rejected.unwrap();
        assert_eq!(rejected.cost.quantity, d("0.6"));
        assert!(rejected.reasons.contains(&GridReason::LiquidationBuffer));

        let terms = grid_terms("100000");
        lot.terms = &terms;
        lot.stop_price = d("149.45");
        let equal = F1SizingRequest {
            lot,
            volatility: d("24.725"),
            ..input
        };
        let report = assess_f1_size(equal).unwrap();
        assert_eq!(report.required_liquidation_buffer, d("49.45"));
        assert_eq!(report.minimum_probe.liquidation_distance, Some(d("49.45")));
        assert!(report.selected.is_none());
        assert!(
            report
                .minimum_probe
                .reasons
                .contains(&GridReason::LiquidationBuffer)
        );
        lot.stop_price = d("149.44");
        let better = assess_f1_size(F1SizingRequest {
            lot,
            volatility: d("24.72"),
            ..input
        })
        .unwrap();
        assert_eq!(better.selected.unwrap().cost.quantity, d("2"));
        lot.stop_price = d("104");
        lot.mark.price = d("1");
        let stressed = assess_f1_size(F1SizingRequest { lot, ..input }).unwrap();
        assert!(stressed.selected.is_none());
        assert!(stressed.minimum_probe.adverse_mark_scenario.unwrap() > d("198.90"));
        assert!(
            stressed
                .minimum_probe
                .reasons
                .contains(&GridReason::StressMark)
        );
    }

    #[test]
    fn f1_grid_refuses_unavailable_tier_wrong_stop_and_unsupported_leverage() {
        use futures_lab::{
            Error, F1SizingRequest, GridReason, LiquidationBoundary, assess_f1_size,
        };
        let spec = spec();
        let stamp = stamp();
        let terms = grid_terms("100000");
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let lot = request(&spec, &stamp, &terms, &estimate, &bids, &asks);
        let input = F1SizingRequest {
            lot,
            volatility: d("2"),
            conservative_equity: d("3000"),
            day_start_equity: d("3000"),
            free_balance: d("3000"),
        };
        let long = assess_f1_size(input).unwrap().selected.unwrap();
        assert_eq!(
            long.current_margin.unwrap().boundary,
            LiquidationBoundary::NoPositiveLong
        );
        assert!(matches!(
            assess_f1_size(F1SizingRequest {
                volatility: d("1.99"),
                ..input
            }),
            Err(Error::InvalidF1Size)
        ));
        let no_tier = self::terms();
        let mut missing = input;
        missing.lot.terms = &no_tier;
        assert!(matches!(assess_f1_size(missing), Err(Error::MarginTerms)));
        let mut stale = input;
        stale.lot.mark.effective_at_ms -= 501;
        assert!(matches!(assess_f1_size(stale), Err(Error::InvalidLotCost)));
        let mut unsupported = self::spec();
        unsupported.min_leverage = d("2");
        let mut changed = input;
        changed.lot.spec = &unsupported;
        let result = assess_f1_size(changed).unwrap();
        assert!(result.selected.is_none());
        assert!(
            result
                .minimum_probe
                .reasons
                .contains(&GridReason::LeverageUnsupported)
        );
        let mut changed = input;
        changed.lot.quantity = d("99");
        assert_eq!(
            assess_f1_size(changed)
                .unwrap()
                .selected
                .unwrap()
                .cost
                .quantity,
            long.cost.quantity
        );
        let mut invalid_tick = self::spec();
        invalid_tick.tick_size = d("0.05");
        let mut off_tick = input;
        off_tick.lot.spec = &invalid_tick;
        assert!(matches!(
            assess_f1_size(off_tick),
            Err(Error::InvalidLotCost)
        ));
    }

    #[test]
    fn f1_grid_checks_both_tiers_and_explicit_skip_status() {
        use futures_lab::{
            F1SizingRequest, GridDisposition, GridReason, RiskSchedule, RiskTier, assess_f1_size,
        };
        let spec = spec();
        let stamp = stamp();
        let mut terms = terms();
        terms
            .append_tier(TermVersion {
                revision: 1,
                effective_from_ms: AT - 1000,
                effective_until_ms: AT + 1000,
                available_at_ms: AT,
                source_ref: "synthetic-tier-steps".into(),
                evidence: EvidenceKind::Scenario,
                value: RiskSchedule {
                    tiers: vec![
                        RiskTier {
                            id: 1,
                            symbol: "ETHUSDT".into(),
                            limit_notional: d("100"),
                            maintenance_margin_percent: d("0.5"),
                            initial_margin_percent: d("2"),
                            lowest: true,
                            max_leverage: d("50"),
                            maintenance_margin_deduction: Decimal::ZERO,
                        },
                        RiskTier {
                            id: 2,
                            symbol: "ETHUSDT".into(),
                            limit_notional: d("200"),
                            maintenance_margin_percent: d("1"),
                            initial_margin_percent: d("4"),
                            lowest: false,
                            max_leverage: d("25"),
                            maintenance_margin_deduction: d("0.5"),
                        },
                    ],
                },
            })
            .unwrap();
        let estimate = estimate();
        let bids = [level("100", "3")];
        let asks = [level("100.03", "3")];
        let mut lot = request(&spec, &stamp, &terms, &estimate, &bids, &asks);
        lot.side = PositionSide::Short;
        lot.stop_price = d("104");
        lot.mark.price = d("100.02");
        let input = F1SizingRequest {
            lot,
            volatility: d("2"),
            conservative_equity: d("100000"),
            day_start_equity: d("100000"),
            free_balance: d("100000"),
        };
        let report = assess_f1_size(input).unwrap();
        assert_eq!(report.disposition, GridDisposition::ScenarioCandidate);
        let selected = report.selected.unwrap();
        assert_eq!(selected.cost.quantity, d("1"));
        assert_eq!(selected.current_margin.as_ref().unwrap().entry_tier_id, 1);
        assert_eq!(selected.current_margin.as_ref().unwrap().mark_tier_id, 2);
        assert_eq!(selected.stressed_margin.as_ref().unwrap().mark_tier_id, 2);
        assert_eq!(selected.liquidation_distance, Some(d("94.41")));
        assert!(
            report
                .next_rejected
                .unwrap()
                .reasons
                .contains(&GridReason::LiquidationBuffer)
        );
        let skip = assess_f1_size(F1SizingRequest {
            conservative_equity: Decimal::ZERO,
            ..input
        })
        .unwrap();
        assert_eq!(skip.disposition, GridDisposition::SkipSize);
        assert!(skip.selected.is_none());
    }

    #[test]
    fn f1_grid_honors_exact_market_cap_and_contract_minimum() {
        use futures_lab::{CostReason, F1SizingRequest, assess_f1_size};
        let mut spec = spec();
        spec.max_market_qty = d("0.7");
        let stamp = stamp();
        let terms = grid_terms("100000");
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let input = F1SizingRequest {
            lot: request(&spec, &stamp, &terms, &estimate, &bids, &asks),
            volatility: d("2"),
            conservative_equity: d("3000"),
            day_start_equity: d("3000"),
            free_balance: d("3000"),
        };
        let report = assess_f1_size(input).unwrap();
        assert_eq!(report.upper_quantity, d("0.7"));
        assert_eq!(report.selected.unwrap().cost.quantity, d("0.7"));
        let next = report.next_rejected.unwrap();
        assert_eq!(next.cost.quantity, d("0.8"));
        assert!(next.cost.reasons.contains(&CostReason::AboveMarketMaximum));
    }

    #[test]
    fn depth_consumed_once_and_rounded_adversely() {
        use futures_lab::CostReason;
        let s = spec();
        let stamp = stamp();
        let terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "0.5"), level("99.90", "0.5")];
        let asks = [
            level("100", "0.6"),
            level("100.10", "0.4"),
            level("100.20", "2"),
        ];
        let mut input = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        let r = assess_lot_cost(input).unwrap();
        assert_eq!(r.entry_depth, d("1"));
        assert_eq!(r.exit_depth, d("1"));
        assert_eq!(r.entry_bad, Some(d("100.10")));
        assert_eq!(r.exit_bad, Some(d("95.90")));
        assert_eq!(r.price_loss, Some(d("4.20")));
        input.quantity = d("1.1");
        let refused = assess_lot_cost(input).unwrap();
        assert_eq!(
            refused.reasons,
            vec![CostReason::EntryDepth, CostReason::ExitDepth]
        );
        assert_eq!(refused.total_loss, None);
        assert_eq!(refused.entry_bad, None);
        assert_eq!(refused.exit_bad, None);
        input.quantity = d("0.5");
        let small = assess_lot_cost(input).unwrap();
        assert_eq!(small.entry_bad, Some(d("100.05")));
        assert_eq!(small.exit_bad, Some(d("95.94")));
    }

    #[test]
    fn short_and_stress_profiles_preserve_cost_sign_and_mark_shift() {
        use futures_lab::FundingBasisKind;
        let s = spec();
        let stamp = stamp();
        let terms = terms();
        let estimate = estimate();
        let bids = [level("100", "2")];
        let asks = [level("100.03", "2")];
        let mut input = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        input.side = PositionSide::Short;
        input.stop_price = d("104");
        input.mark.price = d("100.02");
        let r = assess_lot_cost(input).unwrap();
        assert_eq!(r.entry_bad, Some(d("99.95")));
        assert_eq!(r.exit_bad, Some(d("104.07")));
        assert_eq!(r.price_loss, Some(d("4.12")));
        assert_eq!(
            r.funding_basis,
            FundingBasisKind::SpecificationBoundScenario
        );
        assert_eq!(r.funding_stress_notional, Some(d("104.07")));
        assert!(r.funding_reserve.unwrap() > Decimal::ZERO);
        input.profile = CostProfile::Stress;
        let stress = assess_lot_cost(input).unwrap();
        assert_eq!(stress.entry_bad, Some(d("99.85")));
        assert_eq!(stress.exit_bad, Some(d("104.17")));
        assert!(stress.total_loss.unwrap() > r.total_loss.unwrap());
    }

    #[test]
    fn minima_are_checked_at_adverse_prices_and_exit_separately() {
        use futures_lab::CostReason;
        let mut s = spec();
        s.min_notional = d("10");
        let stamp = stamp();
        let terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let mut input = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        input.quantity = d("0.1");
        let r = assess_lot_cost(input).unwrap();
        assert_eq!(r.reasons, vec![CostReason::BelowExitMinimum]);
        assert_eq!(r.entry_notional, Some(d("10.005")));
        assert_eq!(r.exit_notional, Some(d("9.594")));
        input.quantity = d("0.2");
        assert!(assess_lot_cost(input).unwrap().reasons.is_empty());
        input.quantity = d("0.11");
        assert!(assess_lot_cost(input).is_err());
    }

    #[test]
    fn stale_future_crossed_or_off_tick_inputs_fail_closed() {
        use futures_lab::Error;
        let s = spec();
        let stamp = stamp();
        let terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let original = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        let mut cases = Vec::new();
        let mut r = original;
        r.mark.effective_at_ms = AT - 501;
        cases.push(r);
        let mut r = original;
        r.book.available_at_ms = AT + 1;
        cases.push(r);
        let mut r = original;
        r.book.symbol = "BTCUSDT";
        cases.push(r);
        let mut r = original;
        r.reference_price = d("100.001");
        cases.push(r);
        let mut r = original;
        r.stop_price = d("100");
        cases.push(r);
        let crossed = [level("100.01", "2")];
        let mut r = original;
        r.book.bids = &crossed;
        cases.push(r);
        let unordered = [level("100.10", "1"), level("100", "1")];
        let mut r = original;
        r.book.asks = &unordered;
        cases.push(r);
        let duplicates = [level("100", "1"), level("100", "1")];
        let mut r = original;
        r.book.asks = &duplicates;
        cases.push(r);
        let off_tick = [level("100.001", "1")];
        let mut r = original;
        r.book.asks = &off_tick;
        cases.push(r);
        for case in cases {
            assert!(matches!(assess_lot_cost(case), Err(Error::InvalidLotCost)));
        }
        let empty = TradingTerms::new("ETHUSDT").unwrap();
        let mut missing = original;
        missing.terms = &empty;
        assert!(matches!(assess_lot_cost(missing), Err(Error::LotCostTerms)));
        let wrong = FundingEstimate {
            symbol: estimate.symbol.clone(),
            settlement_ms: estimate.settlement_ms + 60_000,
            estimated_rate: estimate.estimated_rate,
            available_at_ms: AT,
            receipt: "wrong".into(),
        };
        let mut mismatch = original;
        mismatch.estimate = &wrong;
        assert!(matches!(
            assess_lot_cost(mismatch),
            Err(Error::LotCostTerms)
        ));
        assert!(assess_lot_cost(original).is_ok());
    }

    fn history_fixture(step: u64) -> futures_lab::FundingHistory {
        use futures_lab::{FundingHistory, FundingPageEvidence, SettledFunding};
        let start = AT - 30 * 86_400_000;
        let mut records = Vec::new();
        for t in (start.div_ceil(step) * step..AT).step_by(step as usize) {
            records.push(SettledFunding {
                settlement_ms: t,
                settled_rate: d("0.0001"),
                available_at_ms: AT,
                receipt: "history".into(),
            });
        }
        let count = records.len();
        records[count - 2].settled_rate = d("-0.0003");
        records[count - 1].settled_rate = d("0.0009");
        FundingHistory {
            version: 1,
            symbol: "ETHUSDT".into(),
            start_ms: start,
            end_exclusive_ms: AT,
            checked_at_ms: AT,
            availability_basis: "rest_receipt_not_historical_arrival",
            records,
            pages: vec![FundingPageEvidence {
                start_ms: start,
                end_exclusive_ms: AT,
                limit: 200,
                rows: count,
                saturated: false,
                stamp: Stamp {
                    effective_at_ms: AT,
                    available_at_ms: AT,
                    raw_sha256: "b".repeat(64),
                    receipt: "history".into(),
                },
            }],
        }
    }

    #[test]
    fn historical_p99_uses_only_complete_previous_window_and_current_absolute_rate() {
        use futures_lab::{Error, FundingBasisKind};
        let mut s = spec();
        s.funding_interval_minutes = 240;
        let mut terms = terms();
        let step = 14_400_000;
        terms
            .append_interval(TermVersion {
                revision: 2,
                effective_from_ms: AT - 30 * 86_400_000,
                effective_until_ms: AT + 8 * 86_400_000,
                available_at_ms: AT - 1,
                source_ref: "historical-fixture".into(),
                evidence: EvidenceKind::Historical,
                value: FundingInterval {
                    minutes: 240,
                    anchor_ms: step,
                },
            })
            .unwrap();
        let stamp = stamp();
        let mut estimate = estimate();
        estimate.settlement_ms = AT.div_ceil(step) * step;
        estimate.estimated_rate = d("-0.0002");
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let history = history_fixture(step);
        assert_eq!(history.records.len(), 180);
        let mut input = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        input.funding_basis = FundingBasis::Historical(&history);
        let r = assess_lot_cost(input).unwrap();
        assert_eq!(r.funding_basis, FundingBasisKind::HistoricalP99);
        assert_eq!(r.funding_history_count, 180);
        assert_eq!(r.funding_history_sha256.as_ref().unwrap().len(), 64);
        assert_eq!(r.funding_history_range, Some((AT - 30 * 86_400_000, AT)));
        assert_eq!(r.funding_rate_abs, d("0.0003"));
        assert_eq!(r.funding_settlements, 42);
        assert!(!r.funding_assumed_schedule);
        let stronger = FundingEstimate {
            symbol: estimate.symbol.clone(),
            settlement_ms: estimate.settlement_ms,
            estimated_rate: d("-0.0004"),
            available_at_ms: AT,
            receipt: "stronger".into(),
        };
        let mut current = input;
        current.estimate = &stronger;
        assert_eq!(
            assess_lot_cost(current).unwrap().funding_rate_abs,
            d("0.0004")
        );
        let mut gap = history_fixture(step);
        gap.records.remove(0);
        gap.pages[0].rows -= 1;
        let mut missing = input;
        missing.funding_basis = FundingBasis::Historical(&gap);
        assert!(matches!(
            assess_lot_cost(missing),
            Err(Error::LotCostHistory)
        ));
        let mut late = history_fixture(step);
        late.checked_at_ms = AT + 1;
        let mut future = input;
        future.funding_basis = FundingBasis::Historical(&late);
        assert!(matches!(
            assess_lot_cost(future),
            Err(Error::LotCostHistory)
        ));
    }

    #[test]
    fn known_funding_schedule_change_and_unknown_extension_are_distinct() {
        let s = spec();
        let stamp = stamp();
        let mut terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let boundary = AT + 86_400_000;
        let stop = AT + 7 * 86_400_000 + 5001;
        terms
            .append_interval(TermVersion {
                revision: 2,
                effective_from_ms: AT - 10_000,
                effective_until_ms: boundary,
                available_at_ms: AT,
                source_ref: "first-period".into(),
                evidence: EvidenceKind::Scenario,
                value: FundingInterval {
                    minutes: 480,
                    anchor_ms: 28_800_000,
                },
            })
            .unwrap();
        terms
            .append_interval(TermVersion {
                revision: 3,
                effective_from_ms: boundary,
                effective_until_ms: stop,
                available_at_ms: AT,
                source_ref: "future-known-period".into(),
                evidence: EvidenceKind::Scenario,
                value: FundingInterval {
                    minutes: 120,
                    anchor_ms: 7_200_000,
                },
            })
            .unwrap();
        let r = assess_lot_cost(request(&s, &stamp, &terms, &estimate, &bids, &asks)).unwrap();
        let from = AT - 5000;
        let count = (from.div_ceil(28_800_000) * 28_800_000..boundary)
            .step_by(28_800_000)
            .count()
            + (boundary.div_ceil(7_200_000) * 7_200_000..stop)
                .step_by(7_200_000)
                .count();
        assert_eq!(r.funding_settlements, count);
        assert_eq!(r.funding_interval_revisions, vec![2, 3]);
        assert!(!r.funding_assumed_schedule);
    }

    #[test]
    fn known_future_fee_increases_exit_cost_but_unavailable_revision_does_not() {
        let s = spec();
        let stamp = stamp();
        let mut terms = terms();
        let estimate = estimate();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        terms
            .append_fee(TermVersion {
                revision: 2,
                effective_from_ms: AT + 1000,
                effective_until_ms: AT + 8 * 86_400_000,
                available_at_ms: AT,
                source_ref: "known-fee".into(),
                evidence: EvidenceKind::Scenario,
                value: FeeRates {
                    maker_rate: Decimal::ZERO,
                    taker_rate: d("0.001"),
                },
            })
            .unwrap();
        terms
            .append_fee(TermVersion {
                revision: 3,
                effective_from_ms: AT + 1000,
                effective_until_ms: AT + 8 * 86_400_000,
                available_at_ms: AT + 1,
                source_ref: "unavailable-fee".into(),
                evidence: EvidenceKind::Scenario,
                value: FeeRates {
                    maker_rate: Decimal::ZERO,
                    taker_rate: d("0.01"),
                },
            })
            .unwrap();
        let r = assess_lot_cost(request(&s, &stamp, &terms, &estimate, &bids, &asks)).unwrap();
        assert_eq!(r.taker_fee, d("0.00055"));
        assert_eq!(r.exit_taker_fee, d("0.001"));
        assert_eq!(r.exit_fee_revision, 2);
        assert!(!r.fee_assumed_schedule);
        assert_eq!(r.fee_open, Some(d("0.0550275")));
        assert_eq!(r.fee_close, Some(d("0.09594")));
    }

    #[test]
    fn funding_reserves_both_boundaries_of_exact_seven_day_window() {
        let s = spec();
        let mut stamp = stamp();
        let mut terms = terms();
        let mut estimate = estimate();
        let now = estimate.settlement_ms;
        stamp.effective_at_ms = now;
        stamp.available_at_ms = now;
        estimate.available_at_ms = now;
        terms
            .append_fee(TermVersion {
                revision: 2,
                effective_from_ms: now - 10_000,
                effective_until_ms: now + 8 * 86_400_000,
                available_at_ms: now,
                source_ref: "fixture-fee".into(),
                evidence: EvidenceKind::Scenario,
                value: FeeRates {
                    maker_rate: Decimal::ZERO,
                    taker_rate: d("0.00055"),
                },
            })
            .unwrap();
        terms
            .append_interval(TermVersion {
                revision: 2,
                effective_from_ms: now - 10_000,
                effective_until_ms: now + 8 * 86_400_000,
                available_at_ms: now,
                source_ref: "fixture-interval".into(),
                evidence: EvidenceKind::Scenario,
                value: FundingInterval {
                    minutes: 480,
                    anchor_ms: 28_800_000,
                },
            })
            .unwrap();
        let bids = [level("99.97", "2")];
        let asks = [level("100", "2")];
        let mut r = request(&s, &stamp, &terms, &estimate, &bids, &asks);
        r.as_of_ms = now;
        r.mark.effective_at_ms = now;
        r.mark.available_at_ms = now;
        r.book.effective_at_ms = now;
        r.book.available_at_ms = now;
        let x = assess_lot_cost(r).unwrap();
        assert_eq!(x.funding_settlements, 22);
        assert!(!x.funding_assumed_schedule);
    }
}
