use futures_lab::{
    EvidenceKind, FeeRates, LedgerMark, LedgerView, LiquidationBoundary, MarginMode, MarginRequest,
    MarginStatus, PositionSide, RiskSchedule, RiskTier, TermVersion, TradingTerms, assess_margin,
};
use rust_decimal::Decimal;

const AT: u64 = 1_798_000_000_000;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn tier(id: u64, limit: &str, mm: &str, max_leverage: &str, deduction: &str) -> RiskTier {
    let leverage = d(max_leverage);
    RiskTier {
        id,
        symbol: "ETHUSDT".into(),
        limit_notional: d(limit),
        maintenance_margin_percent: d(mm),
        initial_margin_percent: Decimal::from(100) / leverage,
        lowest: id == 1,
        max_leverage: leverage,
        maintenance_margin_deduction: d(deduction),
    }
}

fn terms(tiers: Vec<RiskTier>, fee: &str) -> TradingTerms {
    let mut terms = TradingTerms::new("ETHUSDT").unwrap();
    terms.append_tier(version(RiskSchedule { tiers })).unwrap();
    terms
        .append_fee(version(FeeRates {
            maker_rate: d("0"),
            taker_rate: d(fee),
        }))
        .unwrap();
    terms
}

fn version<T>(value: T) -> TermVersion<T> {
    TermVersion {
        revision: 1,
        effective_from_ms: AT - 1000,
        effective_until_ms: AT + 1000,
        available_at_ms: AT - 1000,
        source_ref: "documented-illustration".into(),
        evidence: EvidenceKind::Scenario,
        value,
    }
}

fn view(
    side: PositionSide,
    qty: &str,
    entry: &str,
    mark: &str,
    collateral: &str,
    reserve: &str,
) -> LedgerView {
    let collateral = d(collateral);
    let reserve = d(reserve);
    LedgerView {
        wallet_balance: collateral + reserve + d("100"),
        realized_pnl: d("0"),
        fees_paid: d("0"),
        collateral,
        close_reserve: reserve,
        free_balance: d("100"),
        open_quantity: d(qty),
        open_entry_notional: d(qty) * d(entry),
        unrealized_pnl: None,
        mark_equity: None,
        position_epoch: Some(1),
        side: Some(side),
        opening: false,
        mark: Some(LedgerMark {
            price: d(mark),
            effective_at_ms: AT,
            available_at_ms: AT,
        }),
        funding_net: d("0"),
    }
}

fn req<'a>(view: &'a LedgerView, terms: &'a TradingTerms, leverage: &str) -> MarginRequest<'a> {
    MarginRequest {
        mode: MarginMode::IsolatedUta20250902,
        symbol: "ETHUSDT",
        view,
        terms,
        leverage: d(leverage),
        tick_size: d("0.01"),
        last_price: Some(d("40000")),
        as_of_ms: AT,
        max_mark_age_ms: 100,
    }
}

#[test]
fn mark_can_liquidate_before_last_trade() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let view = view(PositionSide::Long, "1", "40000", "39000", "800", "21.56");
    let result = assess_margin(req(&view, &terms, "50")).unwrap();
    assert!(result.liquidation_triggered);
    assert_eq!(result.status, MarginStatus::Liquidation);
    assert_eq!(
        result.boundary,
        LiquidationBoundary::Positive {
            price: d("39396.99"),
            tier_id: 1
        }
    );
    assert!(result.last_price.unwrap() > d("39396.99"));
}

#[test]
fn official_liquidation_example_and_short_formula() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let long = view(PositionSide::Long, "1", "40000", "40000", "3800", "21.56");
    let result = assess_margin(req(&long, &terms, "50")).unwrap();
    assert_eq!(result.initial_margin, d("800"));
    assert_eq!(result.estimated_close_reserve, d("21.56"));
    assert_eq!(result.initial_margin_with_close_reserve, d("821.56"));
    assert_eq!(result.maintenance_margin_with_close_reserve, d("221.56"));
    // Official example displays 36380.25; the conservative cent tick is 36380.26.
    assert_eq!(
        result.boundary,
        LiquidationBoundary::Positive {
            price: d("36380.26"),
            tier_id: 1
        }
    );
    let mut request = req(&long, &terms, "50");
    request.tick_size = d("0.000001");
    match assess_margin(request).unwrap().boundary {
        LiquidationBoundary::Positive { price, .. } => assert_eq!(price.round_dp(2), d("36380.25")),
        other => panic!("{other:?}"),
    }
    let short = view(PositionSide::Short, "1", "40000", "40000", "3800", "22.44");
    let result = assess_margin(req(&short, &terms, "50")).unwrap();
    assert_eq!(result.estimated_close_reserve, d("22.44"));
    assert_eq!(
        result.boundary,
        LiquidationBoundary::Positive {
            price: d("43580.44"),
            tier_id: 1
        }
    );
    assert_eq!(result.status, MarginStatus::WithinModel);
}

#[test]
fn official_order_cost_and_mark_im_reference() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let long = view(PositionSide::Long, "1", "50000", "50500", "5000", "24.75");
    let result = assess_margin(req(&long, &terms, "10")).unwrap();
    assert_eq!(result.order_cost, d("5052.25"));
    assert_eq!(result.estimated_open_fee, d("27.5"));
    assert_eq!(result.estimated_close_reserve, d("24.75"));
    assert_eq!(result.initial_margin, d("5000"));
    assert_eq!(result.mark_initial_margin_reference, d("5050"));
    assert_eq!(result.maintenance_margin, d("252.5"));

    let long = view(
        PositionSide::Long,
        "0.5",
        "50000",
        "50500",
        "2500",
        "12.375",
    );
    let short = view(
        PositionSide::Short,
        "0.5",
        "50000",
        "50500",
        "2500",
        "15.125",
    );
    let result = assess_margin(req(&long, &terms, "10")).unwrap();
    assert_eq!(
        result.mark_initial_margin_reference + result.estimated_close_reserve,
        d("2537.375")
    );
    let result = assess_margin(req(&short, &terms, "10")).unwrap();
    assert_eq!(
        result.mark_initial_margin_reference + result.estimated_close_reserve,
        d("2540.125")
    );
}

#[test]
fn official_tier_deduction_and_inclusive_boundary() {
    let terms = terms(
        vec![
            tier(1, "100000", "2", "25", "0"),
            tier(2, "200000", "2.5", "20", "500"),
            tier(3, "300000", "3", "16.67", "1500"),
            tier(4, "400000", "3.5", "14.29", "3000"),
            tier(5, "500000", "4", "12.5", "5000"),
        ],
        "0.00055",
    );
    let short = view(PositionSide::Short, "100", "4000", "4000", "40000", "242");
    let report = assess_margin(req(&short, &terms, "10")).unwrap();
    assert_eq!(report.mark_tier_id, 4);
    assert_eq!(report.initial_margin, d("40000"));
    assert_eq!(report.maintenance_margin, d("11000"));
    assert_eq!(report.maintenance_margin_with_close_reserve, d("11242"));
    let above = view(
        PositionSide::Short,
        "100",
        "4000",
        "4000.01",
        "40000",
        "242",
    );
    let report = assess_margin(req(&above, &terms, "10")).unwrap();
    assert_eq!(report.mark_tier_id, 5);
    assert_eq!(report.maintenance_margin, d("11000.04"));
}

#[test]
fn liquidation_root_uses_tier_at_boundary_not_mark() {
    let terms = terms(
        vec![
            tier(1, "1000", "2", "25", "0"),
            tier(2, "2000", "2.5", "20", "5"),
        ],
        "0",
    );
    let short = view(PositionSide::Short, "1", "1000", "1000", "100", "0");
    let report = assess_margin(req(&short, &terms, "10")).unwrap();
    assert_eq!(report.mark_tier_id, 1);
    assert_eq!(
        report.boundary,
        LiquidationBoundary::Positive {
            price: d("1078.04"),
            tier_id: 2
        }
    );
    assert!(!report.liquidation_triggered);
    let at = view(PositionSide::Short, "1", "1000", "1078.04", "100", "0");
    assert!(
        assess_margin(req(&at, &terms, "10"))
            .unwrap()
            .liquidation_triggered
    );
    let long = view(PositionSide::Long, "1", "1050", "1050", "105", "0");
    let report = assess_margin(req(&long, &terms, "10")).unwrap();
    assert_eq!(report.mark_tier_id, 2);
    assert_eq!(
        report.boundary,
        LiquidationBoundary::Positive {
            price: d("964.29"),
            tier_id: 1
        }
    );
    let at = view(PositionSide::Long, "1", "1050", "964.29", "105", "0");
    assert!(
        assess_margin(req(&at, &terms, "10"))
            .unwrap()
            .liquidation_triggered
    );
}

#[test]
fn exact_root_on_tier_boundary_uses_lower_tier() {
    let terms = terms(
        vec![
            tier(1, "1000", "2", "25", "0"),
            tier(2, "2000", "2.5", "20", "5"),
        ],
        "0",
    );
    let short = view(PositionSide::Short, "1", "900", "1000", "120", "0");
    let result = assess_margin(req(&short, &terms, "10")).unwrap();
    assert_eq!(
        result.boundary,
        LiquidationBoundary::Positive {
            price: d("1000"),
            tier_id: 1
        }
    );
    assert!(result.liquidation_triggered);
}

#[test]
fn tier_leverage_and_unknown_boundary_fail_closed() {
    let tiers = vec![
        tier(1, "1000", "2", "25", "0"),
        tier(2, "2000", "2.5", "20", "5"),
    ];
    let terms = terms(tiers, "0");
    let short = view(PositionSide::Short, "1", "1000", "1000.01", "40", "0");
    let report = assess_margin(req(&short, &terms, "25")).unwrap();
    assert_eq!(report.status, MarginStatus::TierLeverageExceeded);
    let short = view(PositionSide::Short, "1", "1900", "1900", "1900", "0");
    let report = assess_margin(req(&short, &terms, "1")).unwrap();
    assert_eq!(report.boundary, LiquidationBoundary::OutsideKnownTiers);
    assert_eq!(report.status, MarginStatus::UnknownBoundary);
    let short = view(PositionSide::Short, "1", "1900", "2000.01", "1900", "0");
    assert!(matches!(
        assess_margin(req(&short, &terms, "1")),
        Err(futures_lab::Error::MarginTierCoverage)
    ));
}

#[test]
fn one_x_long_has_no_positive_boundary_until_collateral_debit() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let long = view(PositionSide::Long, "1", "100", "100", "100", "0");
    let result = assess_margin(req(&long, &terms, "1")).unwrap();
    assert_eq!(result.boundary, LiquidationBoundary::NoPositiveLong);
    assert_eq!(result.estimated_close_reserve, d("0"));
    assert_eq!(result.status, MarginStatus::WithinModel);
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = futures_lab::create_ledger(
        &dir.path().join("margin.ndjson"),
        futures_lab::LedgerSpec {
            run_id: "margin".into(),
            account_id: "virtual".into(),
            symbol: "ETHUSDT".into(),
            initial_balance: d("100.055"),
        },
    )
    .unwrap();
    let at = AT - 20_000;
    ledger
        .apply(futures_lab::LedgerEvent::OpenFill {
            position_epoch: 1,
            intent_id: "open".into(),
            fill_id: "fill".into(),
            side: PositionSide::Long,
            quantity: d("1"),
            price: d("100"),
            fee_rate: d("0.00055"),
            collateral: d("100"),
            close_reserve: d("0"),
            effective_at_ms: at,
            available_at_ms: at + 1,
        })
        .unwrap();
    ledger
        .apply(futures_lab::LedgerEvent::FinishOpening {
            position_epoch: 1,
            intent_id: "open".into(),
            available_at_ms: at + 2,
        })
        .unwrap();
    let settlement = AT - 10_000;
    ledger
        .apply(futures_lab::LedgerEvent::SettleFunding {
            position_epoch: 1,
            symbol: "ETHUSDT".into(),
            settled: futures_lab::SettledFunding {
                settlement_ms: settlement,
                settled_rate: d("0.01"),
                available_at_ms: settlement + 1,
                receipt: "fixture".into(),
            },
            mark: futures_lab::FundingMark {
                price: d("100"),
                effective_at_ms: settlement,
                available_at_ms: settlement + 1,
                source_ref: "fixture".into(),
            },
            fills_complete_through_ms: settlement + 5000,
            available_at_ms: settlement + 5001,
        })
        .unwrap();
    ledger
        .apply(futures_lab::LedgerEvent::Mark {
            position_epoch: 1,
            mark_id: "mark".into(),
            price: d("100"),
            effective_at_ms: AT,
            available_at_ms: AT,
        })
        .unwrap();
    let result = assess_margin(req(ledger.view(), &terms, "1")).unwrap();
    assert_eq!(result.actual_collateral, d("99"));
    assert_eq!(result.initial_margin_shortfall, d("1"));
    assert_eq!(
        result.boundary,
        LiquidationBoundary::Positive {
            price: d("1.01"),
            tier_id: 1
        }
    );
    assert_eq!(result.status, MarginStatus::InsufficientMargin);
    assert!(!result.liquidation_triggered);
}

#[test]
fn reserve_is_not_double_charged_and_shortfall_is_explicit() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let mut long = view(PositionSide::Long, "1", "40000", "40000", "800", "21.56");
    let result = assess_margin(req(&long, &terms, "50")).unwrap();
    assert_eq!(result.order_cost, d("843.56"));
    assert_eq!(result.adjusted_extra_margin, d("0"));
    let prior = long.clone();
    long.close_reserve = d("0");
    long.free_balance += d("21.56");
    let result = assess_margin(req(&long, &terms, "50")).unwrap();
    assert_eq!(result.reserve_shortfall, d("21.56"));
    assert_eq!(result.status, MarginStatus::InsufficientMargin);
    assert!(result.adjusted_extra_margin < d("0"));
    assert_eq!(long.wallet_balance, prior.wallet_balance);
}

#[test]
fn unknown_mode_or_mark_or_future_terms_never_ready() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let mut long = view(PositionSide::Long, "1", "40000", "40000", "800", "21.56");
    for mode in [
        MarginMode::Unknown,
        MarginMode::Cross,
        MarginMode::Portfolio,
    ] {
        let mut input = req(&long, &terms, "50");
        input.mode = mode;
        assert!(matches!(
            assess_margin(input),
            Err(futures_lab::Error::UnsupportedMarginMode)
        ));
    }
    let mut input = req(&long, &terms, "50");
    input.as_of_ms = AT - 1;
    assert!(matches!(
        assess_margin(input),
        Err(futures_lab::Error::InvalidMargin)
    ));
    let mut input = req(&long, &terms, "50");
    input.as_of_ms = AT + 1001;
    input.max_mark_age_ms = 2000;
    assert!(matches!(
        assess_margin(input),
        Err(futures_lab::Error::MarginTerms)
    ));
    let mut input = req(&long, &terms, "50");
    input.as_of_ms = AT + 101;
    assert!(matches!(
        assess_margin(input),
        Err(futures_lab::Error::InvalidMargin)
    ));
    long.mark = None;
    assert!(matches!(
        assess_margin(req(&long, &terms, "50")),
        Err(futures_lab::Error::InvalidMargin)
    ));
}

#[test]
fn inconsistent_deduction_and_overflow_rejected() {
    let terms = terms(
        vec![
            tier(1, "1000", "2", "25", "0"),
            tier(2, "2000", "2.5", "20", "5.01"),
        ],
        "0",
    );
    let long = view(PositionSide::Long, "1", "1000", "1000", "100", "0");
    assert!(matches!(
        assess_margin(req(&long, &terms, "10")),
        Err(futures_lab::Error::MarginTierCoverage)
    ));
    let terms = self::terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0");
    let mut long = long;
    long.open_quantity = Decimal::MAX;
    assert!(matches!(
        assess_margin(req(&long, &terms, "10")),
        Err(futures_lab::Error::Arithmetic)
    ));
}

#[test]
fn short_mark_not_last_and_terms_only_known_at_decision() {
    let mut terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0.00055");
    let mut later = version(FeeRates {
        maker_rate: d("0"),
        taker_rate: d("0.001"),
    });
    later.revision = 2;
    later.available_at_ms = AT + 1;
    terms.append_fee(later).unwrap();
    let short = view(PositionSide::Short, "1", "40000", "41000", "800", "22.44");
    let mut input = req(&short, &terms, "50");
    input.last_price = Some(d("40000"));
    let old = assess_margin(input).unwrap();
    assert!(old.liquidation_triggered);
    assert_eq!(old.fee_revision, 1);
    let mut input = req(&short, &terms, "50");
    input.as_of_ms = AT + 1;
    let new = assess_margin(input).unwrap();
    assert_eq!(new.fee_revision, 2);
    assert_eq!(new.taker_fee_rate, d("0.001"));
    assert!(new.reserve_shortfall > d("0"));
    assert!(new.liquidation_triggered);
}

#[test]
fn short_boundary_below_first_tick_cannot_appear_safe() {
    let terms = terms(vec![tier(1, "1000000", "0.5", "50", "0")], "0");
    let short = view(PositionSide::Short, "1", "0.001", "0.001", "0.0001", "0");
    let report = assess_margin(req(&short, &terms, "10")).unwrap();
    assert_eq!(report.boundary, LiquidationBoundary::AllPositiveMarks);
    assert!(report.liquidation_triggered);
}
