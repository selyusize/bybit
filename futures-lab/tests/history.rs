use futures_lab::{CandleInterval, Error, HistoryRequest, read_history};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const HOUR: u64 = 3_600_000;
const START: u64 = 480_000 * HOUR;
const NOW: u64 = START + 10 * HOUR;

fn bar(start: u64, mark: bool) -> Value {
    if mark {
        json!([start.to_string(), "101.125", "103", "100", "102"])
    } else {
        json!([
            start.to_string(),
            "100",
            "105",
            "99",
            "103.125",
            "2.5",
            "254.3"
        ])
    }
}

fn page(symbol: &str, interval_ms: u64, indices: &[u64], mark: bool) -> Value {
    let rows: Vec<_> = indices
        .iter()
        .map(|n| bar(START + n * interval_ms, mark))
        .collect();
    json!({"retCode":0,"retMsg":"OK","time":NOW-100,
        "result":{"category":"linear","symbol":symbol,"list":rows}})
}

fn target(mark: bool, symbol: &str, interval: u64, first: u64, end: u64, limit: u16) -> String {
    let endpoint = if mark { "mark-price-kline" } else { "kline" };
    format!(
        "/v5/market/{endpoint}?category=linear&symbol={symbol}&interval={interval}&start={first}&end={}&limit={limit}",
        end - 1
    )
}

struct Reply {
    path: String,
    status: u16,
    body: String,
}

fn response(
    mark: bool,
    symbol: &str,
    interval_ms: u64,
    begin: u64,
    end: u64,
    indices: &[u64],
    limit: u16,
) -> Reply {
    Reply {
        path: target(
            mark,
            symbol,
            interval_ms / 60_000,
            START + begin * interval_ms,
            START + end * interval_ms,
            limit,
        ),
        status: 200,
        body: page(symbol, interval_ms, indices, mark).to_string(),
    }
}

fn serve(replies: Vec<Reply>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for reply in replies {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("missing request: {error}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), format!("GET {} HTTP/1.1", reply.path));
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line.trim_end().is_empty() {
                    break;
                }
                let name = line.to_ascii_lowercase();
                assert!(!name.starts_with("authorization:"));
                assert!(!name.starts_with("x-bapi-"));
            }
            write!(socket,"HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",reply.status,reply.body.len(),reply.body).unwrap();
        }
    });
    (format!("http://{addr}"), handle)
}

fn request(
    symbol: &str,
    interval: CandleInterval,
    bars: u64,
    page_size: u16,
) -> HistoryRequest<'_> {
    let ms = match interval {
        CandleInterval::Hour => HOUR,
        CandleInterval::Minute => 60_000,
    };
    HistoryRequest {
        symbol,
        interval,
        start_ms: START,
        end_ms: START + bars * ms,
        page_size,
    }
}

fn receipts(path: &Path) -> Vec<Value> {
    std::fs::read_dir(path)
        .unwrap()
        .map(|e| serde_json::from_slice(&std::fs::read(e.unwrap().path()).unwrap()).unwrap())
        .collect()
}

#[tokio::test]
async fn pages_overlap_but_bars_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let replies = vec![
        response(false, "BTCUSDT", HOUR, 2, 5, &[4, 3, 2], 3),
        response(false, "BTCUSDT", HOUR, 0, 3, &[2, 1, 0], 3),
        response(true, "BTCUSDT", HOUR, 2, 5, &[4, 3, 2], 3),
        response(true, "BTCUSDT", HOUR, 0, 3, &[2, 1, 0], 3),
    ];
    let (url, server) = serve(replies);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 5, 3),
        || NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(result.contract.len(), 5);
    assert_eq!(result.mark.len(), 5);
    assert_eq!(result.pages.len(), 4);
    for (index, (contract, mark)) in result.contract.iter().zip(&result.mark).enumerate() {
        assert_eq!(contract.start_ms, START + index as u64 * HOUR);
        assert_eq!(mark.start_ms, contract.start_ms);
        assert_eq!(contract.effective_at_ms, contract.start_ms + HOUR);
        assert_eq!(contract.available_at_ms, NOW);
        assert_eq!(contract.values.close, "103.125".parse::<Decimal>().unwrap());
        assert_eq!(
            contract.values.volume_base,
            Some("2.5".parse::<Decimal>().unwrap())
        );
        assert_eq!(mark.values.volume_base, None);
        assert_eq!(mark.values.turnover_quote, None);
    }
    assert_eq!(receipts(dir.path()).len(), 4);
}

#[tokio::test]
async fn conflict_on_shared_page_edge_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut older = response(false, "BTCUSDT", HOUR, 0, 3, &[2, 1, 0], 3);
    let mut changed: Value = serde_json::from_str(&older.body).unwrap();
    changed["result"]["list"][0][4] = json!("104");
    older.body = changed.to_string();
    let (url, server) = serve(vec![
        response(false, "BTCUSDT", HOUR, 2, 5, &[4, 3, 2], 3),
        older,
    ]);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 5, 3),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result,Err(Error::HistoryConflict("contract",at)) if at==START+2*HOUR));
    assert_eq!(receipts(dir.path()).len(), 2);
}

#[tokio::test]
async fn missing_hour_is_never_filled_from_another_page_or_mark() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = serve(vec![response(false, "BTCUSDT", HOUR, 2, 5, &[4, 2], 3)]);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 5, 3),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result,Err(Error::HistoryGap("contract",at)) if at==START+3*HOUR));
    assert_eq!(receipts(dir.path()).len(), 1);
}

#[tokio::test]
async fn missing_mark_bar_does_not_use_contract_close() {
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = serve(vec![
        response(false, "ETHUSDT", HOUR, 0, 2, &[1, 0], 2),
        response(true, "ETHUSDT", HOUR, 0, 2, &[0], 2),
    ]);
    let result = read_history(
        &url,
        dir.path(),
        request("ETHUSDT", CandleInterval::Hour, 2, 2),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result,Err(Error::HistoryGap("mark",at)) if at==START+HOUR));
    assert_eq!(receipts(dir.path()).len(), 2);
}

#[tokio::test]
async fn minute_history_and_receipts_keep_exact_bounds_and_bytes() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let replies = vec![
        response(false, "ETHUSDT", 60_000, 1, 4, &[3, 1, 2], 3),
        response(false, "ETHUSDT", 60_000, 0, 2, &[1, 0], 2),
        response(true, "ETHUSDT", 60_000, 1, 4, &[2, 3, 1], 3),
        response(true, "ETHUSDT", 60_000, 0, 2, &[0, 1], 2),
    ];
    let raw: Vec<_> = replies.iter().map(|r| r.body.clone()).collect();
    let (url, server) = serve(replies);
    let result = read_history(
        &url,
        dir.path(),
        request("ETHUSDT", CandleInterval::Minute, 4, 3),
        || NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        result.availability_basis,
        "rest_receipt_not_historical_arrival"
    );
    assert_eq!(result.checked_at_ms, NOW);
    for (i, p) in result.pages.iter().enumerate() {
        let receipt: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(&p.stamp.receipt)).unwrap())
                .unwrap();
        let body: Vec<u8> = serde_json::from_value(receipt["body"].clone()).unwrap();
        assert_eq!(body, raw[i].as_bytes());
        assert_eq!(p.stamp.raw_sha256, hex::encode(Sha256::digest(&body)));
        assert_eq!(receipt["body_sha256"], p.stamp.raw_sha256);
        assert_eq!(receipt["history"]["start_ms"], p.start_ms);
        assert_eq!(receipt["history"]["end_exclusive_ms"], p.end_exclusive_ms);
        assert_eq!(
            receipt["history"]["end_inclusive_ms"],
            p.end_exclusive_ms - 1
        );
        assert_eq!(receipt["history"]["limit"], p.limit);
        assert_eq!(receipt["history"]["interval_minutes"], 1);
        assert_eq!(receipt["history"]["attempt"], 1);
        assert_eq!(receipt["requested_at_ms"], NOW);
        assert_eq!(receipt["received_at_ms"], NOW);
        assert_eq!(receipt["version"], 2);
    }
    assert_eq!(result.contract.len(), 4);
    assert_eq!(result.mark.len(), 4);
    assert_eq!(result.contract[3].effective_at_ms, START + 4 * 60_000);
    assert_eq!(result.contract[0].receipt, result.pages[1].stamp.receipt);
    assert_eq!(result.contract[1].receipt, result.pages[0].stamp.receipt);
    assert_eq!(result.mark[0].receipt, result.pages[3].stamp.receipt);
}

#[tokio::test]
async fn open_range_and_invalid_requests_never_touch_http() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    assert!(matches!(
        read_history(
            &url,
            dir.path(),
            request("BTCUSDT", CandleInterval::Hour, 11, 3),
            || NOW
        )
        .await,
        Err(Error::UnclosedHistory)
    ));
    for mut req in [
        request("SOLUSDT", CandleInterval::Hour, 2, 2),
        request("BTCUSDT", CandleInterval::Hour, 2, 1),
        request("BTCUSDT", CandleInterval::Hour, 2, 1001),
        request("BTCUSDT", CandleInterval::Hour, 300, 2),
        request("BTCUSDT", CandleInterval::Hour, 100_001, 1000),
    ] {
        let clock = req.end_ms + HOUR;
        let result = read_history(&url, dir.path(), req, || clock).await;
        assert!(matches!(
            result,
            Err(Error::InvalidHistoryRange | Error::UnknownInstrument)
        ));
        req.start_ms += 1;
        let result = read_history(&url, dir.path(), req, || clock).await;
        assert!(matches!(
            result,
            Err(Error::InvalidHistoryRange | Error::UnknownInstrument)
        ));
    }
    assert!(listener.accept().is_err());
    assert!(receipts(dir.path()).is_empty());
}

#[tokio::test]
async fn server_clock_must_confirm_closed_bar() {
    let dir = tempfile::tempdir().unwrap();
    let mut reply = response(false, "BTCUSDT", HOUR, 0, 2, &[1, 0], 2);
    let mut payload: Value = serde_json::from_str(&reply.body).unwrap();
    payload["time"] = json!(START + 2 * HOUR - 1);
    reply.body = payload.to_string();
    let (url, server) = serve(vec![reply]);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 2, 2),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::UnclosedHistory)));
    assert_eq!(receipts(dir.path()).len(), 1);
}

#[tokio::test]
async fn invalid_symbol_category_ohlc_and_row_shape_fail_closed() {
    for case in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        let mut reply = response(false, "BTCUSDT", HOUR, 0, 2, &[1, 0], 2);
        let mut body: Value = serde_json::from_str(&reply.body).unwrap();
        match case {
            0 => body["result"]["symbol"] = json!("ETHUSDT"),
            1 => body["result"]["category"] = json!("spot"),
            2 => body["result"]["list"][0][2] = json!("90"),
            3 => body["result"]["list"][0][5] = json!("-1"),
            4 => body["result"]["list"][0][0] = json!((START + 2 * HOUR).to_string()),
            _ => body["result"]["list"][0] = bar(START + HOUR, true),
        }
        reply.body = body.to_string();
        let (url, server) = serve(vec![reply]);
        let result = read_history(
            &url,
            dir.path(),
            request("BTCUSDT", CandleInterval::Hour, 2, 2),
            || NOW,
        )
        .await;
        server.join().unwrap();
        assert!(matches!(
            result,
            Err(Error::InvalidHistoryPage | Error::MarketDecode)
        ));
        assert_eq!(receipts(dir.path()).len(), 1);
    }
}

#[tokio::test]
async fn transient_retries_are_bounded_and_archived() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1);
    first.status = 503;
    first.body = "temporary".into();
    let mut second = response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1);
    second.body = json!({"retCode":10016,"retMsg":"temporary","time":NOW}).to_string();
    let (url, server) = serve(vec![
        first,
        second,
        response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1),
        response(true, "BTCUSDT", HOUR, 0, 1, &[0], 1),
    ]);
    let start = Instant::now();
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 1, 3),
        || NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert!(start.elapsed() >= Duration::from_secs(3));
    assert_eq!(result.contract.len(), 1);
    let mut captured = receipts(dir.path());
    captured.retain(|v| v["endpoint"] == "/v5/market/kline");
    captured.sort_by_key(|v| v["history"]["attempt"].as_u64().unwrap());
    assert_eq!(captured.len(), 3);
    assert_eq!(captured[0]["status"], 503);
    assert_eq!(captured[1]["history"]["attempt"], 2);
    assert_eq!(captured[2]["history"]["attempt"], 3);
    assert_eq!(captured[2]["body_sha256"], result.pages[0].stamp.raw_sha256);
}

#[tokio::test]
async fn no_fourth_attempt_and_no_retries_on_restrictions() {
    for (status, count) in [(503, 3), (403, 1), (429, 1), (400, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let replies = (0..count)
            .map(|_| {
                let mut r = response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1);
                r.status = status;
                r.body = "failure".into();
                r
            })
            .collect();
        let (url, server) = serve(replies);
        let result = read_history(
            &url,
            dir.path(),
            request("BTCUSDT", CandleInterval::Hour, 1, 2),
            || NOW,
        )
        .await;
        server.join().unwrap();
        assert!(matches!(result,Err(Error::MarketHttp(code)) if code==status));
        assert_eq!(receipts(dir.path()).len(), count);
    }
}

#[tokio::test]
async fn receipt_failure_blocks_decode_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing");
    let (url, server) = serve(vec![response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1)]);
    let result = read_history(
        &url,
        &path,
        request("BTCUSDT", CandleInterval::Hour, 1, 2),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::MarketArchive)));
    assert!(!path.exists());
}

#[tokio::test]
async fn clock_regression_between_attempts_stops_before_new_request() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let mut retry = response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1);
    retry.status = 503;
    let (url, server) = serve(vec![retry]);
    let calls = AtomicUsize::new(0);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 1, 2),
        || match calls.fetch_add(1, Ordering::Relaxed) {
            0 => NOW,
            1 => NOW + 10,
            2 => NOW + 20,
            _ => NOW + 15,
        },
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::HistoryClock)));
    assert_eq!(receipts(dir.path()).len(), 1);
}

#[tokio::test]
async fn api_rate_limit_is_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let mut reply = response(false, "BTCUSDT", HOUR, 0, 1, &[0], 1);
    reply.body = json!({"retCode":10006,"retMsg":"rate limit","time":NOW}).to_string();
    let (url, server) = serve(vec![reply]);
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 1, 2),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::MarketApi(10006))));
    assert_eq!(receipts(dir.path()).len(), 1);
}

#[tokio::test]
async fn no_response_has_a_receipt_for_each_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for _ in 0..3 {
            let deadline = Instant::now() + Duration::from_secs(8);
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("missing retry: {error}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
        }
    });
    let result = read_history(
        &url,
        dir.path(),
        request("BTCUSDT", CandleInterval::Hour, 1, 2),
        || NOW,
    )
    .await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::MarketTransport)));
    let mut captured = receipts(dir.path());
    captured.sort_by_key(|r| r["history"]["attempt"].as_u64().unwrap());
    assert_eq!(captured.len(), 3);
    for (index, r) in captured.iter().enumerate() {
        assert_eq!(r["history"]["attempt"], index as u64 + 1);
        assert!(r["status"].is_null());
        assert_eq!(r["complete"], false);
        assert_eq!(r["body"], json!([]));
    }
}

const DAY: u64 = 24 * HOUR;
const HISTORY_NOW: u64 = START + 2 * DAY;

fn funding_response(start: u64, end: u64, limit: u16, rows: &[(u64, &str)]) -> Reply {
    let list:Vec<_>=rows.iter().map(|(at,rate)|json!({"symbol":"BTCUSDT","fundingRate":rate,"fundingRateTimestamp":at.to_string()})).collect();
    Reply {
        path: format!(
            "/v5/market/funding/history?category=linear&symbol=BTCUSDT&startTime={start}&endTime={}&limit={limit}",
            end - 1
        ),
        status: 200,
        body:
            json!({"retCode":0,"time":HISTORY_NOW-100,"result":{"category":"linear","list":list}})
                .to_string(),
    }
}

#[tokio::test]
async fn estimated_rate_is_not_settlement() {
    use futures_lab::{
        AssessmentRequest, EvidenceKind, FundingEstimate, FundingInterval, FundingRequest,
        TermVersion, TradingTerms, assess_history, read_funding_history,
    };
    let dir = tempfile::tempdir().unwrap();
    let (url, server) = serve(vec![funding_response(START, START + DAY, 200, &[])]);
    let funding = read_funding_history(
        &url,
        dir.path(),
        FundingRequest {
            symbol: "BTCUSDT",
            start_ms: START,
            end_ms: START + DAY,
            page_size: 200,
        },
        || HISTORY_NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    let mut terms = TradingTerms::new("BTCUSDT").unwrap();
    terms
        .append_interval(TermVersion {
            revision: 1,
            effective_from_ms: START,
            effective_until_ms: START + DAY,
            available_at_ms: START - 1,
            source_ref: "fixture:interval".into(),
            evidence: EvidenceKind::Historical,
            value: FundingInterval {
                minutes: 480,
                anchor_ms: START,
            },
        })
        .unwrap();
    let estimates = [FundingEstimate {
        symbol: "BTCUSDT".into(),
        settlement_ms: START + 8 * HOUR,
        estimated_rate: Decimal::new(1, 4),
        available_at_ms: START + HOUR,
        receipt: "forecast".into(),
    }];
    let report = assess_history(AssessmentRequest {
        start_ms: START,
        end_ms: START + DAY,
        as_of_ms: HISTORY_NOW,
        interval: CandleInterval::Hour,
        candles: None,
        funding: Some(&funding),
        terms: &terms,
        estimates: &estimates,
    })
    .unwrap();
    let day = &report.days[0];
    assert_eq!(day.estimates_seen, 1);
    assert_eq!(day.settled_seen, 0);
    assert_eq!(
        day.missing_settlements,
        vec![START, START + 8 * HOUR, START + 16 * HOUR]
    );
    assert_eq!(day.fee_missing_ms, DAY);
    assert!(!day.screening_ready);
}

#[tokio::test]
async fn saturated_funding_pages_split_and_preserve_unique_settlements() {
    use futures_lab::{FundingRequest, read_funding_history};
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let replies = vec![
        funding_response(
            START,
            START + DAY,
            2,
            &[(START + 16 * HOUR, "-0.0002"), (START + 8 * HOUR, "0.0001")],
        ),
        funding_response(
            START + 12 * HOUR,
            START + DAY,
            2,
            &[(START + 16 * HOUR, "-0.0002")],
        ),
        funding_response(
            START,
            START + 12 * HOUR,
            2,
            &[(START + 8 * HOUR, "0.0001"), (START, "0")],
        ),
        funding_response(
            START + 6 * HOUR,
            START + 12 * HOUR,
            2,
            &[(START + 8 * HOUR, "0.0001")],
        ),
        funding_response(START, START + 6 * HOUR, 2, &[(START, "0")]),
    ];
    let raw: Vec<_> = replies.iter().map(|r| r.body.clone()).collect();
    let (url, server) = serve(replies);
    let history = read_funding_history(
        &url,
        dir.path(),
        FundingRequest {
            symbol: "BTCUSDT",
            start_ms: START,
            end_ms: START + DAY,
            page_size: 2,
        },
        || HISTORY_NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        history
            .records
            .iter()
            .map(|r| r.settlement_ms)
            .collect::<Vec<_>>(),
        vec![START, START + 8 * HOUR, START + 16 * HOUR]
    );
    assert_eq!(history.records[0].settled_rate, Decimal::ZERO);
    assert_eq!(history.records[2].settled_rate, Decimal::new(-2, 4));
    assert_eq!(history.records[2].available_at_ms, HISTORY_NOW);
    assert_eq!(history.pages.iter().filter(|p| p.saturated).count(), 2);
    assert_eq!(history.pages.iter().filter(|p| !p.saturated).count(), 3);
    for (i, p) in history.pages.iter().enumerate() {
        let receipt: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(&p.stamp.receipt)).unwrap())
                .unwrap();
        let body: Vec<u8> = serde_json::from_value(receipt["body"].clone()).unwrap();
        assert_eq!(body, raw[i].as_bytes());
        assert_eq!(p.stamp.raw_sha256, hex::encode(Sha256::digest(&body)));
        assert_eq!(receipt["version"], 3);
        assert!(receipt.get("history").is_none());
        assert_eq!(receipt["funding"]["start_ms"], p.start_ms);
        assert_eq!(receipt["funding"]["end_exclusive_ms"], p.end_exclusive_ms);
        assert_eq!(
            receipt["funding"]["end_inclusive_ms"],
            p.end_exclusive_ms - 1
        );
        assert_eq!(receipt["funding"]["attempt"], 1);
    }
}

#[tokio::test]
async fn conflicting_or_disappearing_saturated_row_is_not_accepted() {
    use futures_lab::{FundingRequest, read_funding_history};
    for changed in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut right = vec![];
        if changed {
            right.push((START + 16 * HOUR, "0.0009"));
        }
        let (url, server) = serve(
            vec![
                funding_response(
                    START,
                    START + DAY,
                    2,
                    &[(START + 16 * HOUR, "0.0002"), (START + 8 * HOUR, "0.0001")],
                ),
                funding_response(START + 12 * HOUR, START + DAY, 2, &right),
            ]
            .into_iter()
            .chain(if changed {
                vec![]
            } else {
                vec![funding_response(
                    START,
                    START + 12 * HOUR,
                    2,
                    &[(START + 8 * HOUR, "0.0001")],
                )]
            })
            .collect(),
        );
        let result = read_funding_history(
            &url,
            dir.path(),
            FundingRequest {
                symbol: "BTCUSDT",
                start_ms: START,
                end_ms: START + DAY,
                page_size: 2,
            },
            || HISTORY_NOW,
        )
        .await;
        server.join().unwrap();
        if changed {
            assert!(
                matches!(result,Err(Error::HistoryConflict("funding",at)) if at==START+16*HOUR)
            );
        } else {
            assert!(
                matches!(result,Err(Error::HistoryGap("funding_page",at)) if at==START+16*HOUR)
            );
        }
    }
}

#[tokio::test]
async fn estimated_payload_or_out_of_window_funding_never_accepted() {
    use futures_lab::{FundingRequest, read_funding_history};
    for case in 0..4 {
        let dir = tempfile::tempdir().unwrap();
        let mut r = funding_response(START, START + DAY, 200, &[(START + HOUR, "0.0001")]);
        let mut body: Value = serde_json::from_str(&r.body).unwrap();
        match case {
            0 => {
                body["result"]["list"][0] = json!({"symbol":"BTCUSDT","estimatedFundingRate":"0.0001","nextFundingTime":(START+HOUR).to_string()})
            }
            1 => body["result"]["list"][0]["symbol"] = json!("ETHUSDT"),
            2 => {
                body["result"]["list"][0]["fundingRateTimestamp"] = json!((START + DAY).to_string())
            }
            _ => body["result"]["list"][0]["fundingRate"] = json!("1"),
        }
        r.body = body.to_string();
        let (url, server) = serve(vec![r]);
        let result = read_funding_history(
            &url,
            dir.path(),
            FundingRequest {
                symbol: "BTCUSDT",
                start_ms: START,
                end_ms: START + DAY,
                page_size: 200,
            },
            || HISTORY_NOW,
        )
        .await;
        server.join().unwrap();
        assert!(matches!(
            result,
            Err(Error::InvalidFundingHistory | Error::MarketDecode)
        ));
        assert_eq!(receipts(dir.path()).len(), 1);
    }
}

fn term<T>(
    revision: u64,
    from: u64,
    until: u64,
    available: u64,
    value: T,
) -> futures_lab::TermVersion<T> {
    futures_lab::TermVersion {
        revision,
        effective_from_ms: from,
        effective_until_ms: until,
        available_at_ms: available,
        source_ref: format!("fixture:term-{revision}"),
        evidence: futures_lab::EvidenceKind::Historical,
        value,
    }
}

fn fee(rate: Decimal) -> futures_lab::FeeRates {
    futures_lab::FeeRates {
        maker_rate: Decimal::new(1, 4),
        taker_rate: rate,
    }
}

fn risk() -> futures_lab::RiskSchedule {
    futures_lab::RiskSchedule {
        tiers: vec![futures_lab::RiskTier {
            id: 1,
            symbol: "BTCUSDT".into(),
            limit_notional: Decimal::from(300_000),
            maintenance_margin_percent: Decimal::new(5, 1),
            initial_margin_percent: Decimal::ONE,
            lowest: true,
            max_leverage: Decimal::from(100),
            maintenance_margin_deduction: Decimal::ZERO,
        }],
    }
}

fn complete_terms() -> futures_lab::TradingTerms {
    use futures_lab::{FundingInterval, TradingTerms};
    let mut terms = TradingTerms::new("BTCUSDT").unwrap();
    terms
        .append_fee(term(
            1,
            START,
            START + DAY,
            START - 1,
            fee(Decimal::new(55, 5)),
        ))
        .unwrap();
    terms
        .append_tier(term(1, START, START + DAY, START - 1, risk()))
        .unwrap();
    terms
        .append_interval(term(
            1,
            START,
            START + 12 * HOUR,
            START - 1,
            FundingInterval {
                minutes: 480,
                anchor_ms: START,
            },
        ))
        .unwrap();
    terms
        .append_interval(term(
            2,
            START + 12 * HOUR,
            START + DAY,
            START - 1,
            FundingInterval {
                minutes: 240,
                anchor_ms: START + 12 * HOUR,
            },
        ))
        .unwrap();
    terms
}

async fn complete_market_day(path: &Path) -> futures_lab::HistoryReport {
    let start = START - HOUR;
    let end = START + DAY;
    let reply = |mark: bool| {
        let mut rows: Vec<_> = (0..25).rev().map(|n| bar(start + n * HOUR, mark)).collect();
        if mark {
            rows[24][2] = json!("106");
            rows[24][3] = json!("95");
        }
        Reply{
            path:target(mark,"BTCUSDT",60,start,end,25),status:200,
            body:json!({"retCode":0,"time":HISTORY_NOW-100,"result":{"category":"linear","symbol":"BTCUSDT","list":rows}}).to_string(),
        }
    };
    let (url, server) = serve(vec![reply(false), reply(true)]);
    let result = read_history(
        &url,
        path,
        HistoryRequest {
            symbol: "BTCUSDT",
            interval: CandleInterval::Hour,
            start_ms: start,
            end_ms: end,
            page_size: 100,
        },
        || HISTORY_NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    result
}

async fn complete_funding_day(path: &Path) -> futures_lab::FundingHistory {
    use futures_lab::{FundingRequest, read_funding_history};
    let rates = vec![
        (START + 20 * HOUR, "0.0001"),
        (START + 16 * HOUR, "-0.0002"),
        (START + 12 * HOUR, "0"),
        (START + 8 * HOUR, "0.0001"),
        (START, "0.0001"),
    ];
    let (url, server) = serve(vec![funding_response(START, START + DAY, 200, &rates)]);
    let result = read_funding_history(
        &url,
        path,
        FundingRequest {
            symbol: "BTCUSDT",
            start_ms: START,
            end_ms: START + DAY,
            page_size: 200,
        },
        || HISTORY_NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    result
}

#[tokio::test]
async fn interval_change_day_coverage_and_mark_bounds() {
    use futures_lab::{AssessmentRequest, assess_history};
    let dir = tempfile::tempdir().unwrap();
    let mut market = complete_market_day(dir.path()).await;
    let funding = complete_funding_day(dir.path()).await;
    let terms = complete_terms();
    let req = |candles: &futures_lab::HistoryReport| {
        assess_history(AssessmentRequest {
            start_ms: START,
            end_ms: START + DAY,
            as_of_ms: HISTORY_NOW,
            interval: CandleInterval::Hour,
            candles: Some(candles),
            funding: Some(&funding),
            terms: &terms,
            estimates: &[],
        })
        .unwrap()
    };
    let result = req(&market);
    let day = &result.days[0];
    assert_eq!(day.interval_revisions, vec![1, 2]);
    assert_eq!(day.settled_seen, 5);
    assert!(day.missing_settlements.is_empty());
    assert!(day.unexpected_settlements.is_empty());
    assert!(!day.funding_coverage_missing);
    assert!(day.screening_ready && day.terms_point_in_time_ready);
    assert!(!day.execution_ready);
    assert_eq!(day.mark_bounds.len(), 5);
    assert_eq!(day.mark_bounds[0].lower, Decimal::from(95));
    assert_eq!(day.mark_bounds[0].upper, Decimal::from(106));
    assert_eq!(day.mark_bounds[0].receipts.len(), 2);
    market.mark.retain(|b| b.start_ms != START + 12 * HOUR);
    let broken = req(&market);
    assert_eq!(broken.days[0].missing_mark_bars, vec![START + 12 * HOUR]);
    assert!(
        broken.days[0]
            .missing_settlement_mark
            .contains(&(START + 12 * HOUR))
    );
    assert!(!broken.days[0].screening_ready);
}

#[tokio::test]
async fn late_fee_correction_does_not_change_earlier_as_of_report() {
    use futures_lab::{AssessmentRequest, assess_history};
    let dir = tempfile::tempdir().unwrap();
    let market = complete_market_day(dir.path()).await;
    let funding = complete_funding_day(dir.path()).await;
    let mut terms = complete_terms();
    let report = |terms: &futures_lab::TradingTerms, as_of: u64| {
        assess_history(AssessmentRequest {
            start_ms: START,
            end_ms: START + DAY,
            as_of_ms: as_of,
            interval: CandleInterval::Hour,
            candles: Some(&market),
            funding: Some(&funding),
            terms,
            estimates: &[],
        })
        .unwrap()
    };
    let before = serde_json::to_value(report(&terms, HISTORY_NOW)).unwrap();
    terms
        .append_fee(term(
            2,
            START,
            START + DAY,
            HISTORY_NOW + 1,
            fee(Decimal::new(1, 3)),
        ))
        .unwrap();
    assert_eq!(terms.fee_at(START, HISTORY_NOW).unwrap().revision, 1);
    assert_eq!(terms.fee_at(START, HISTORY_NOW + 1).unwrap().revision, 2);
    assert_eq!(
        serde_json::to_value(report(&terms, HISTORY_NOW)).unwrap(),
        before
    );
    let later = report(&terms, HISTORY_NOW + 1);
    assert_eq!(later.days[0].fee_revisions, vec![2]);
    assert_eq!(later.days[0].late_terms_ms, DAY);
    assert!(!later.days[0].terms_point_in_time_ready);
    assert!(later.days[0].screening_ready);
    assert!(!later.days[0].execution_ready);
}

#[tokio::test]
async fn second_day_gaps_are_explicit_and_current_tariff_is_not_history() {
    use futures_lab::{AssessmentRequest, EvidenceKind, assess_history};
    let dir = tempfile::tempdir().unwrap();
    let market = complete_market_day(dir.path()).await;
    let funding = complete_funding_day(dir.path()).await;
    let mut terms = complete_terms();
    let mut now = term(
        2,
        START + DAY,
        START + 2 * DAY,
        HISTORY_NOW,
        fee(Decimal::new(55, 5)),
    );
    now.evidence = EvidenceKind::CurrentSnapshot;
    terms.append_fee(now).unwrap();
    let result = assess_history(AssessmentRequest {
        start_ms: START,
        end_ms: START + 2 * DAY,
        as_of_ms: HISTORY_NOW,
        interval: CandleInterval::Hour,
        candles: Some(&market),
        funding: Some(&funding),
        terms: &terms,
        estimates: &[],
    })
    .unwrap();
    assert!(result.days[0].screening_ready);
    let day = &result.days[1];
    assert_eq!(day.missing_contract_bars.len(), 24);
    assert_eq!(day.missing_mark_bars.len(), 24);
    assert!(day.funding_coverage_missing);
    assert_eq!(day.fee_missing_ms, DAY);
    assert_eq!(day.tier_missing_ms, DAY);
    assert_eq!(day.interval_missing_ms, DAY);
    assert!(day.term_gaps.iter().any(|g| g.kind == "fee"
        && g.reason == "not_historical"
        && g.start_ms == START + DAY
        && g.end_exclusive_ms == START + 2 * DAY));
    assert!(!day.screening_ready);
}

#[test]
fn term_series_rejects_rewrites_regressing_publication_and_invalid_risk() {
    use futures_lab::{FundingInterval, TradingTerms};
    let mut terms = TradingTerms::new("BTCUSDT").unwrap();
    terms
        .append_fee(term(1, START, START + DAY, START, fee(Decimal::new(1, 3))))
        .unwrap();
    assert!(
        terms
            .append_fee(term(
                1,
                START,
                START + DAY,
                START + 1,
                fee(Decimal::new(2, 3))
            ))
            .is_err()
    );
    assert!(
        terms
            .append_fee(term(
                2,
                START,
                START + DAY,
                START - 1,
                fee(Decimal::new(2, 3))
            ))
            .is_err()
    );
    assert!(
        terms
            .append_fee(term(
                2,
                START,
                START + DAY,
                START + 1,
                fee(Decimal::new(-1, 3))
            ))
            .is_err()
    );
    let mut invalid = risk();
    invalid.tiers[0].maintenance_margin_percent = Decimal::from(2);
    assert!(
        terms
            .append_tier(term(1, START, START + DAY, START, invalid))
            .is_err()
    );
    terms
        .append_tier(term(1, START, START + DAY, START, risk()))
        .unwrap();
    assert!(
        terms
            .append_interval(term(
                1,
                START,
                START + DAY,
                START,
                FundingInterval {
                    minutes: 0,
                    anchor_ms: START
                }
            ))
            .is_err()
    );
    assert_eq!(terms.fee_at(START, START + 1).unwrap().revision, 1);
    assert!(terms.fee_at(START, START - 1).is_none());
    assert!(terms.fee_at(START + DAY, START + DAY).is_none());
}

#[tokio::test]
async fn missing_or_unexpected_settlement_and_tampered_funding_page_are_visible() {
    use futures_lab::{AssessmentRequest, FundingRequest, assess_history, read_funding_history};
    let dir = tempfile::tempdir().unwrap();
    let terms = complete_terms();
    let rows = [
        (START, "0"),
        (START + 8 * HOUR, "0.0001"),
        (START + 13 * HOUR, "0.0001"),
        (START + 16 * HOUR, "0.0001"),
        (START + 20 * HOUR, "0.0001"),
    ];
    let (url, server) = serve(vec![funding_response(START, START + DAY, 200, &rows)]);
    let mut funding = read_funding_history(
        &url,
        dir.path(),
        FundingRequest {
            symbol: "BTCUSDT",
            start_ms: START,
            end_ms: START + DAY,
            page_size: 200,
        },
        || HISTORY_NOW,
    )
    .await
    .unwrap();
    server.join().unwrap();
    let report = |history: &futures_lab::FundingHistory| {
        assess_history(AssessmentRequest {
            start_ms: START,
            end_ms: START + DAY,
            as_of_ms: HISTORY_NOW,
            interval: CandleInterval::Hour,
            candles: None,
            funding: Some(history),
            terms: &terms,
            estimates: &[],
        })
    };
    let outcome = report(&funding).unwrap();
    assert_eq!(outcome.days[0].missing_settlements, vec![START + 12 * HOUR]);
    assert_eq!(
        outcome.days[0].unexpected_settlements,
        vec![START + 13 * HOUR]
    );
    funding.pages[0].rows = 4;
    assert!(matches!(report(&funding), Err(Error::InvalidAssessment)));
}

#[tokio::test]
async fn funding_retry_receipts_and_explicit_restrictions() {
    use futures_lab::{FundingRequest, read_funding_history};
    let dir = tempfile::tempdir().unwrap();
    let mut fail = funding_response(START, START + DAY, 200, &[]);
    fail.status = 503;
    fail.body = "temporary".into();
    let (url, server) = serve(vec![
        fail,
        funding_response(START, START + DAY, 200, &[(START, "-0.0001")]),
    ]);
    let req = FundingRequest {
        symbol: "BTCUSDT",
        start_ms: START,
        end_ms: START + DAY,
        page_size: 200,
    };
    let result = read_funding_history(&url, dir.path(), req, || HISTORY_NOW)
        .await
        .unwrap();
    server.join().unwrap();
    assert_eq!(result.records[0].settled_rate, Decimal::new(-1, 4));
    let mut raw = receipts(dir.path());
    raw.sort_by_key(|r| r["funding"]["attempt"].as_u64().unwrap());
    assert_eq!(raw.len(), 2);
    assert_eq!(raw[0]["status"], 503);
    assert_eq!(raw[1]["funding"]["attempt"], 2);
    assert_eq!(raw[1]["version"], 3);
    let dir = tempfile::tempdir().unwrap();
    let mut forbidden = funding_response(START, START + DAY, 200, &[]);
    forbidden.status = 403;
    let (url, server) = serve(vec![forbidden]);
    let result = read_funding_history(&url, dir.path(), req, || HISTORY_NOW).await;
    server.join().unwrap();
    assert!(matches!(result, Err(Error::MarketHttp(403))));
    assert_eq!(receipts(dir.path()).len(), 1);
}
