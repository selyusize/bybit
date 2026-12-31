use futures_lab::{Error, read_market};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::thread;

const NOW: u64 = 1_798_707_600_000;

fn fixtures(symbol: &str) -> Vec<Value> {
    let (qty, tick, mark) = if symbol == "BTCUSDT" {
        ("0.001", "0.10", "51246.30")
    } else {
        ("0.01", "0.01", "1642.69")
    };
    let envelope = |list: Value| {
        json!({"retCode":0,"retMsg":"OK","time":NOW-100,
            "result":{"category":"linear","list":list,"nextPageCursor":""}})
    };
    vec![
        envelope(
            json!([{"symbol":symbol,"contractType":"LinearPerpetual","status":"Trading",
            "quoteCoin":"USDT","settleCoin":"USDT","deliveryTime":"0","launchTime":"1600000000000",
            "priceFilter":{"minPrice":tick,"maxPrice":"1000000","tickSize":tick},
            "lotSizeFilter":{"minOrderQty":qty,"qtyStep":qty,"minNotionalValue":"5","maxMktOrderQty":"100"},
            "leverageFilter":{"minLeverage":"1","maxLeverage":"100","leverageStep":"0.01"},
            "fundingInterval":480,"upperFundingRate":"0.005","lowerFundingRate":"-0.005"}]),
        ),
        envelope(
            json!([{"symbol":symbol,"lastPrice":mark,"markPrice":mark,"indexPrice":mark,
            "bid1Price":mark,"ask1Price":mark,"bid1Size":"1","ask1Size":"1",
            "fundingRate":"-0.0001","nextFundingTime":(NOW+3_600_000).to_string()}]),
        ),
        envelope(json!([{"id":1,"symbol":symbol,"riskLimitValue":"300000",
            "maintenanceMargin":0.5,"initialMargin":"1","isLowestRisk":1,
            "maxLeverage":"100","mmDeduction":"0"}])),
    ]
}

fn server(symbol: &'static str, responses: Vec<(u16, String)>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for (index, (status, body)) in responses.into_iter().enumerate() {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let endpoint = ["instruments-info", "tickers", "risk-limit"][index];
            assert_eq!(
                line.trim_end(),
                format!("GET /v5/market/{endpoint}?category=linear&symbol={symbol} HTTP/1.1")
            );
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                assert!(!line.to_ascii_lowercase().starts_with("x-bapi-"));
                assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
            }
            write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (format!("http://{addr}"), handle)
}

async fn read_fixture(
    symbol: &'static str,
    responses: Vec<Value>,
    path: &Path,
) -> Result<futures_lab::MarketSnapshot, Error> {
    let (url, _) = server(
        symbol,
        responses
            .into_iter()
            .map(|v| (200, v.to_string()))
            .collect(),
    );
    read_market(&url, path, symbol, 5_000, || NOW).await
}

#[tokio::test]
async fn rejects_wrong_settlement_or_expired_spec() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixtures("BTCUSDT");
    data[0]["result"]["list"][0]["settleCoin"] = json!("USDC");
    let result = read_fixture("BTCUSDT", data, dir.path()).await;
    assert!(matches!(result, Err(Error::InvalidInstrument)));
    let mut data = fixtures("BTCUSDT");
    data[0]["time"] = json!(NOW - 5_001);
    let result = read_fixture("BTCUSDT", data, dir.path()).await;
    assert!(matches!(result, Err(Error::ExpiredSnapshot)));
}

fn archived(path: &Path) -> Vec<Value> {
    std::fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            assert_eq!(path.extension().unwrap(), "json");
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        })
        .collect()
}

#[tokio::test]
async fn btc_and_eth_preserve_exact_values_and_raw_receipts() {
    use rust_decimal::Decimal;
    use sha2::{Digest, Sha256};
    for (symbol, min, tick, mark) in [
        ("BTCUSDT", "0.001", "0.10", "51246.30"),
        ("ETHUSDT", "0.01", "0.01", "1642.69"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let data = fixtures(symbol);
        let result = read_fixture(symbol, data.clone(), dir.path())
            .await
            .unwrap();
        assert_eq!(result.spec.symbol, symbol);
        assert_eq!(result.spec.min_qty, min.parse::<Decimal>().unwrap());
        assert_eq!(result.spec.tick_size, tick.parse::<Decimal>().unwrap());
        assert_eq!(result.ticker.mark_price, mark.parse::<Decimal>().unwrap());
        assert_eq!(
            result.ticker.estimated_funding_rate,
            "-0.0001".parse::<Decimal>().unwrap()
        );
        let forecast = futures_lab::FundingEstimate::from_snapshot(&result);
        assert_eq!(forecast.symbol, symbol);
        assert_eq!(
            forecast.estimated_rate,
            result.ticker.estimated_funding_rate
        );
        assert_eq!(forecast.settlement_ms, result.ticker.next_funding_time_ms);
        assert_eq!(forecast.receipt, result.ticker_stamp.receipt);

        assert_eq!(
            result.tiers[0].maintenance_margin_percent,
            "0.5".parse::<Decimal>().unwrap()
        );
        assert_eq!(result.tiers[0].initial_margin_percent, Decimal::ONE);
        let receipts = archived(dir.path());
        assert_eq!(receipts.len(), 3);
        for (index, stamp) in [
            &result.spec_stamp,
            &result.ticker_stamp,
            &result.tiers_stamp,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(stamp.effective_at_ms, NOW - 100);
            assert_eq!(stamp.available_at_ms, NOW);
            let receipt: Value =
                serde_json::from_slice(&std::fs::read(dir.path().join(&stamp.receipt)).unwrap())
                    .unwrap();
            let raw: Vec<u8> = serde_json::from_value(receipt["body"].clone()).unwrap();
            assert_eq!(raw, data[index].to_string().into_bytes());
            assert_eq!(stamp.raw_sha256, hex::encode(Sha256::digest(&raw)));
            assert_eq!(receipt["body_sha256"], stamp.raw_sha256);
            assert_eq!(receipt["received_at_ms"], NOW);
            assert_eq!(receipt["status"], 200);
            assert_eq!(receipt["complete"], true);
        }
    }
}

#[tokio::test]
async fn rejects_unknown_symbol_without_io_and_missing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let result = read_market("http://127.0.0.1:1", dir.path(), "DOGEUSDT", 5000, || NOW).await;
    assert!(matches!(result, Err(Error::UnknownInstrument)));
    assert!(archived(dir.path()).is_empty());
    let mut data = fixtures("BTCUSDT");
    data[0]["result"]["list"] = json!([]);
    assert!(matches!(
        read_fixture("BTCUSDT", data, dir.path()).await,
        Err(Error::UnknownInstrument)
    ));
}

#[tokio::test]
async fn rejects_wrong_category_type_status_symbol_and_invalid_minima_steps() {
    for (key, value) in [
        ("contractType", json!("LinearFutures")),
        ("status", json!("PreLaunch")),
        ("quoteCoin", json!("USDC")),
        ("symbol", json!("ETHUSDT")),
        ("deliveryTime", json!("1")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut data = fixtures("BTCUSDT");
        data[0]["result"]["list"][0][key] = value;
        assert!(matches!(
            read_fixture("BTCUSDT", data, dir.path()).await,
            Err(Error::InvalidInstrument)
        ));
    }
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixtures("BTCUSDT");
    data[2]["result"]["category"] = json!("inverse");
    assert!(matches!(
        read_fixture("BTCUSDT", data, dir.path()).await,
        Err(Error::InvalidInstrument)
    ));
    for (key, value) in [
        ("minOrderQty", "0"),
        ("qtyStep", "0.002"),
        ("minNotionalValue", "0"),
        ("maxMktOrderQty", "0.0001"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut data = fixtures("BTCUSDT");
        data[0]["result"]["list"][0]["lotSizeFilter"][key] = json!(value);
        assert!(matches!(
            read_fixture("BTCUSDT", data, dir.path()).await,
            Err(Error::InvalidInstrument)
        ));
    }
}

#[tokio::test]
async fn rejects_empty_wrong_duplicate_and_incomplete_tiers() {
    let dir = tempfile::tempdir().unwrap();
    for mutate in [0, 1, 2, 3, 4, 5] {
        let mut data = fixtures("BTCUSDT");
        let tier = data[2]["result"]["list"][0].clone();
        match mutate {
            0 => data[2]["result"]["list"] = json!([]),
            1 => data[2]["result"]["list"][0]["symbol"] = json!("ETHUSDT"),
            2 => data[2]["result"]["list"] = json!([tier.clone(), tier]),
            3 => data[2]["result"]["list"][0]["maintenanceMargin"] = json!("2"),
            4 => data[2]["result"]["list"][0]["isLowestRisk"] = json!(0),
            _ => data[2]["result"]["list"][0]["mmDeduction"] = json!("-1"),
        }
        assert!(matches!(
            read_fixture("BTCUSDT", data, dir.path()).await,
            Err(Error::InvalidRiskTier)
        ));
    }
    let mut data = fixtures("BTCUSDT");
    data[2]["result"]["nextPageCursor"] = json!("cursor");
    assert!(matches!(
        read_fixture("BTCUSDT", data, dir.path()).await,
        Err(Error::IncompleteMarket)
    ));
}

#[tokio::test]
async fn rejects_future_stale_and_crossed_tickers() {
    let dir = tempfile::tempdir().unwrap();
    for time in [NOW - 5_001, NOW + 1] {
        let mut data = fixtures("BTCUSDT");
        data[1]["time"] = json!(time);
        assert!(matches!(
            read_fixture("BTCUSDT", data, dir.path()).await,
            Err(Error::ExpiredSnapshot)
        ));
    }
    for (key, value) in [
        ("markPrice", "0"),
        ("bid1Price", "999999"),
        ("nextFundingTime", "1"),
    ] {
        let mut data = fixtures("BTCUSDT");
        data[1]["result"]["list"][0][key] = json!(value);
        assert!(matches!(
            read_fixture("BTCUSDT", data, dir.path()).await,
            Err(Error::InvalidTicker)
        ));
    }
}

#[tokio::test]
async fn raw_responses_are_persisted_even_on_http_api_or_decode_error() {
    for (status, body) in [
        (403, "forbidden"),
        (
            200,
            r#"{"retCode":10006,"retMsg":"Too many requests","result":{}}"#,
        ),
        (200, "not-json"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (url, worker) = server("BTCUSDT", vec![(status, body.to_owned())]);
        let result = read_market(&url, dir.path(), "BTCUSDT", 5000, || NOW).await;
        worker.join().unwrap();
        match status {
            403 => assert!(matches!(result, Err(Error::MarketHttp(403)))),
            _ if body.contains("retCode") => {
                assert!(matches!(result, Err(Error::MarketApi(10006))))
            }
            _ => assert!(matches!(result, Err(Error::MarketDecode))),
        }
        let raw = archived(dir.path());
        assert_eq!(raw.len(), 1);
        assert_eq!(
            serde_json::from_value::<Vec<u8>>(raw[0]["body"].clone()).unwrap(),
            body.as_bytes()
        );
        assert_eq!(raw[0]["received_at_ms"], NOW);
        assert_eq!(raw[0]["status"], status);
    }
}

#[tokio::test]
async fn missing_archive_fails_before_normalization() {
    let dir = tempfile::tempdir().unwrap();
    let (url, worker) = server("BTCUSDT", vec![(200, "not-json".to_owned())]);
    let result = read_market(&url, &dir.path().join("missing"), "BTCUSDT", 5000, || NOW).await;
    worker.join().unwrap();
    assert!(matches!(result, Err(Error::MarketArchive)));
}

#[tokio::test]
async fn rejects_unexpected_origins() {
    let dir = tempfile::tempdir().unwrap();
    for origin in [
        "https://api.bybit.com/v5/order/create",
        "https://user:pass@api.bybit.com",
        "https://api.bybit.com.example.com",
        "https://api.bybit.com?x=1",
        "http://api.bybit.com",
    ] {
        assert!(matches!(
            read_market(origin, dir.path(), "BTCUSDT", 5000, || NOW).await,
            Err(Error::MarketEndpoint)
        ));
    }
    assert!(archived(dir.path()).is_empty());
}

#[tokio::test]
async fn risk_percent_units_and_new_market_quantity_field_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixtures("BTCUSDT");
    data[2]["result"]["list"][0]["initialMargin"] = json!("0.01");
    data[2]["result"]["list"][0]["maintenanceMargin"] = json!("0.005");
    assert!(matches!(
        read_fixture("BTCUSDT", data, dir.path()).await,
        Err(Error::InvalidRiskTier)
    ));
    let mut data = fixtures("BTCUSDT");
    data[0]["result"]["list"][0]["lotSizeFilter"]["maxMarketOrderQty"] = json!("101");
    assert!(matches!(
        read_fixture("BTCUSDT", data, dir.path()).await,
        Err(Error::InvalidInstrument)
    ));
    let mut data = fixtures("BTCUSDT");
    let lot = data[0]["result"]["list"][0]["lotSizeFilter"]
        .as_object_mut()
        .unwrap();
    lot.remove("maxMktOrderQty");
    lot.insert("maxMarketOrderQty".into(), json!("100"));
    assert!(read_fixture("BTCUSDT", data, dir.path()).await.is_ok());
}

#[tokio::test]
async fn rejects_clock_regression_between_responses() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (url, worker) = server(
        "BTCUSDT",
        fixtures("BTCUSDT")
            .into_iter()
            .map(|value| (200, value.to_string()))
            .collect(),
    );
    let index = AtomicUsize::new(0);
    let moments = [NOW, NOW - 1, NOW, NOW];
    let outcome = read_market(&url, dir.path(), "BTCUSDT", 5000, || {
        moments[index.fetch_add(1, Ordering::SeqCst)]
    })
    .await;
    worker.join().unwrap();
    assert!(matches!(outcome, Err(Error::ExpiredSnapshot)));
}

#[tokio::test]
async fn oversized_body_is_archived_as_incomplete_and_never_parsed() {
    let dir = tempfile::tempdir().unwrap();
    let body = "x".repeat(1024 * 1024 + 1);
    let (url, _) = server("BTCUSDT", vec![(200, body)]);
    let result = read_market(&url, dir.path(), "BTCUSDT", 5000, || NOW).await;
    assert!(matches!(result, Err(Error::MarketResponseTooLarge)));
    let receipts = archived(dir.path());
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["complete"], false);
    assert_eq!(receipts[0]["body"].as_array().unwrap().len(), 1024 * 1024);
}

#[tokio::test]
async fn duplicate_and_unrepresentable_decimal_fields_are_rejected_after_recording() {
    let dir = tempfile::tempdir().unwrap();
    let data = fixtures("BTCUSDT");
    for body in [
        data[0].to_string().replace(
            "\"settleCoin\":\"USDT\"",
            "\"settleCoin\":\"USDC\",\"settleCoin\":\"USDT\"",
        ),
        data[0].to_string().replace(
            "\"minNotionalValue\":\"5\"",
            "\"minNotionalValue\":\"0.000000000000000000000000000001\"",
        ),
    ] {
        let (url, worker) = server("BTCUSDT", vec![(200, body)]);
        assert!(matches!(
            read_market(&url, dir.path(), "BTCUSDT", 5000, || NOW).await,
            Err(Error::MarketDecode)
        ));
        worker.join().unwrap();
    }
    assert_eq!(archived(dir.path()).len(), 2);
}

#[tokio::test]
async fn complete_multi_tier_snapshot_is_sorted_by_position_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixtures("ETHUSDT");
    let first = data[2]["result"]["list"][0].clone();
    let second = json!({"id":2,"symbol":"ETHUSDT","riskLimitValue":"600000",
            "maintenanceMargin":"1","initialMargin":2,"isLowestRisk":0,
            "maxLeverage":"50","mmDeduction":"1500"});
    data[2]["result"]["list"] = json!([second, first]);
    let result = read_fixture("ETHUSDT", data, dir.path()).await.unwrap();
    assert_eq!(
        result.tiers.iter().map(|tier| tier.id).collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(result.tiers[0].lowest);
    assert!(!result.tiers[1].lowest);
    let mut invalid = fixtures("ETHUSDT");
    let first = invalid[2]["result"]["list"][0].clone();
    let second = json!({"id":2,"symbol":"ETHUSDT","riskLimitValue":"600000",
            "maintenanceMargin":"1","initialMargin":2,"isLowestRisk":0,
            "maxLeverage":"50","mmDeduction":"1"});
    invalid[2]["result"]["list"] = json!([first, second]);
    assert!(matches!(
        read_fixture("ETHUSDT", invalid, dir.path()).await,
        Err(Error::InvalidRiskTier)
    ));
}

#[tokio::test]
async fn interrupted_body_is_retained_and_not_treated_as_complete() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(&stream);
        loop {
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            if line.trim_end().is_empty() {
                break;
            }
        }
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\npartial",
            )
            .unwrap();
        stream.flush().unwrap();
    });
    let outcome = read_market(&url, dir.path(), "BTCUSDT", 5000, || NOW).await;
    worker.join().unwrap();
    assert!(matches!(outcome, Err(Error::MarketTransport)));
    let receipts = archived(dir.path());
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["complete"], false);
    assert_eq!(receipts[0]["status"], 200);
    let bytes: Vec<u8> = serde_json::from_value(receipts[0]["body"].clone()).unwrap();
    assert!(b"partial".starts_with(&bytes));
}
