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
