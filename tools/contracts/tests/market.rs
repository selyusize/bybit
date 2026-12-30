use bybit_api::{BybitClient, BybitError, Category, ClientConfig};
use serde_json::json;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinHandle,
    time::timeout,
};

// Only the exchange is simulated. The real SDK builds the request and parses the response.
async fn exchange(response: serde_json::Value) -> (BybitClient, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = ClientConfig::builder("", "")
        .base_url(format!("http://{}", listener.local_addr().unwrap()))
        .timeout(Duration::from_secs(3))
        .build();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
        }
        let body = response.to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        request
    });
    (BybitClient::new(config).unwrap(), server)
}

async fn check_request(server: JoinHandle<String>, path: &str, expected: &[&str]) {
    let request = timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    let mut parts = request.lines().next().unwrap().split_whitespace();
    assert_eq!(parts.next(), Some("GET"));
    let (actual, query) = parts.next().unwrap().split_once('?').unwrap();
    assert_eq!(actual, path);
    let mut args: Vec<_> = query.split('&').collect();
    args.sort_unstable();
    assert_eq!(args, expected);
    assert!(!request.to_ascii_lowercase().contains("x-bapi-"));
}

#[tokio::test]
async fn instrument_preserves_contract_and_decimal_steps() {
    let (client, server) = exchange(json!({
        "retCode":0, "retMsg":"OK", "result":{"category":"linear","list":[{
            "symbol":"BTCUSDT","contractType":"LinearPerpetual","status":"Trading",
            "baseCoin":"BTC","quoteCoin":"USDT","settleCoin":"USDT",
            "priceFilter":{"minPrice":"0.10","maxPrice":"999999.90","tickSize":"0.10"},
            "lotSizeFilter":{"qtyStep":"0.001"}, "newField":true
        }]}
    }))
    .await;
    let result = client
        .get_instruments_info(Category::Linear, Some("BTCUSDT"))
        .await
        .unwrap();
    check_request(
        server,
        "/v5/market/instruments-info",
        &["category=linear", "symbol=BTCUSDT"],
    )
    .await;
    assert_eq!(result.category, "linear");
    let [item] = result.list.as_slice() else {
        panic!("expected exactly one instrument")
    };
    assert_eq!(item.symbol, "BTCUSDT");
    assert_eq!(item.status, "Trading");
    assert_eq!(item.contract_type, "LinearPerpetual");
    assert_eq!(item.base_coin, "BTC");
    assert_eq!(item.quote_coin, "USDT");
    assert_eq!(item.settle_coin, "USDT");
    assert_eq!(item.price_filter.as_ref().unwrap().tick_size, "0.10");
    assert_eq!(item.lot_size_filter.as_ref().unwrap().qty_step, "0.001");
}

#[tokio::test]
async fn recent_trades_keep_distinct_ids_sides_and_block_flag() {
    let (client, server) = exchange(json!({
        "retCode":0,"retMsg":"OK","result":{"category":"linear","list":[
            {"execId":"a","symbol":"ETHUSDT","price":"3000.01","size":"0.001",
             "side":"Buy","time":"1797724800123","isBlockTrade":false,"seq":"42"},
            {"execId":"b","symbol":"ETHUSDT","price":"3000.01","size":"20.000",
             "side":"Sell","time":"1797724800123","isBlockTrade":true,"seq":"42"}
        ]}
    }))
    .await;
    let trades = client
        .get_recent_trades(Category::Linear, "ETHUSDT", Some(2))
        .await
        .unwrap();
    check_request(
        server,
        "/v5/market/recent-trade",
        &["category=linear", "limit=2", "symbol=ETHUSDT"],
    )
    .await;
    assert_eq!(trades.category, "linear");
    let [a, b] = trades.list.as_slice() else {
        panic!("expected both executions")
    };
    assert_eq!(a.symbol, "ETHUSDT");
    assert_eq!(b.symbol, "ETHUSDT");
    assert_eq!(
        (a.exec_id.as_str(), a.side.as_str(), a.is_block_trade),
        ("a", "Buy", false)
    );
    assert_eq!(
        (b.exec_id.as_str(), b.side.as_str(), b.is_block_trade),
        ("b", "Sell", true)
    );
    assert_eq!(
        (a.price.as_str(), a.size.as_str(), a.time.as_str()),
        ("3000.01", "0.001", "1797724800123")
    );
    assert_eq!(b.size, "20.000");
    assert_eq!(b.price, a.price);
    assert_eq!(b.time, a.time);
}

#[tokio::test]
async fn orderbook_keeps_sides_price_size_and_update_id() {
    let (client, server) = exchange(json!({
        "retCode":0, "retMsg":"OK", "result":{
            "s":"BTCUSDT", "ts":1797724800123_u64, "u":4294967297_u64,
            "b":[["90000.10","1.100"],["90000.00","0.003"]],
            "a":[["90000.20","0.012"],["90000.30","2.000"]]
        }
    }))
    .await;
    let book = client
        .get_orderbook(Category::Linear, "BTCUSDT", Some(2))
        .await
        .unwrap();
    check_request(
        server,
        "/v5/market/orderbook",
        &["category=linear", "limit=2", "symbol=BTCUSDT"],
    )
    .await;
    assert_eq!(book.s, "BTCUSDT");
    assert_eq!(book.ts, 1797724800123);
    assert_eq!(book.u, 4294967297);
    assert_eq!(book.b, [["90000.10", "1.100"], ["90000.00", "0.003"]]);
    assert_eq!(book.a, [["90000.20", "0.012"], ["90000.30", "2.000"]]);
}

#[tokio::test]
async fn http_success_does_not_hide_rate_limit() {
    let (client, server) =
        exchange(json!({"retCode":10006,"retMsg":"Too many visits","result":{}})).await;
    let err = client
        .get_orderbook(Category::Linear, "BTCUSDT", Some(50))
        .await
        .unwrap_err();
    check_request(
        server,
        "/v5/market/orderbook",
        &["category=linear", "limit=50", "symbol=BTCUSDT"],
    )
    .await;
    assert!(matches!(err, BybitError::Api { code: 10006, .. }) && err.is_rate_limited());
}

#[tokio::test]
async fn incomplete_trade_is_not_an_empty_success() {
    let (client, server) = exchange(
        json!({"retCode":0,"retMsg":"OK","result":{"category":"linear","list":[
            {"symbol":"ETHUSDT","price":"3000","size":"0.1","side":"Buy","time":"1797724800123"}
        ]}}),
    )
    .await;
    let result = client
        .get_recent_trades(Category::Linear, "ETHUSDT", Some(1))
        .await;
    check_request(
        server,
        "/v5/market/recent-trade",
        &["category=linear", "limit=1", "symbol=ETHUSDT"],
    )
    .await;
    assert!(matches!(result, Err(BybitError::Parse(_))));
}
