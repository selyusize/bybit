use super::{
    receipt::{HistoryBounds, RequestBounds},
    source::PublicSource,
    wire::Envelope,
};
use crate::{
    Error,
    simulation::{
        entity::{
            candle_history::{CandleKind, CandleValues, PageBar},
            market_snapshot::Stamp,
        },
        port::history::{Page, PageRequest, Source},
    },
};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct HistoryList {
    category: String,
    symbol: String,
    list: Vec<Vec<String>>,
    #[serde(rename = "nextPageCursor", default)]
    next_page_cursor: String,
}

fn number(value: &str) -> Result<Decimal, Error> {
    Decimal::from_str_exact(value).map_err(|_| Error::MarketDecode)
}

fn decode_bar(row: &[String], kind: CandleKind) -> Result<PageBar, Error> {
    let (start, open, high, low, close, volume_base, turnover_quote) = match (kind, row) {
        (CandleKind::Contract, [start, open, high, low, close, volume, turnover]) => (
            start,
            open,
            high,
            low,
            close,
            Some(number(volume)?),
            Some(number(turnover)?),
        ),
        (CandleKind::Mark, [start, open, high, low, close]) => {
            (start, open, high, low, close, None, None)
        }
        _ => return Err(Error::MarketDecode),
    };
    Ok(PageBar {
        start_ms: start.parse().map_err(|_| Error::MarketDecode)?,
        values: CandleValues {
            open: number(open)?,
            high: number(high)?,
            low: number(low)?,
            close: number(close)?,
            volume_base,
            turnover_quote,
        },
    })
}

pub(super) fn retryable(error: &Error) -> bool {
    matches!(
        error,
        Error::MarketTransport | Error::MarketHttp(500..=599) | Error::MarketApi(10000 | 10016)
    )
}

impl<C: Fn() -> u64 + Send + Sync> PublicSource<'_, C> {
    async fn history_page(&self, query: PageRequest<'_>, attempt: u8) -> Result<Page, Error> {
        let endpoint = match query.kind {
            CandleKind::Contract => "/v5/market/kline",
            CandleKind::Mark => "/v5/market/mark-price-kline",
        };
        let interval = query.interval.minutes().to_string();
        let start = query.start_ms.to_string();
        let inclusive_end = query
            .end_exclusive_ms
            .checked_sub(1)
            .ok_or(Error::InvalidHistoryRange)?;
        let end = inclusive_end.to_string();
        let limit = query.limit.to_string();
        let raw = self
            .get(
                endpoint,
                query.symbol,
                &[
                    ("category", "linear"),
                    ("symbol", query.symbol),
                    ("interval", &interval),
                    ("start", &start),
                    ("end", &end),
                    ("limit", &limit),
                ],
                Some(RequestBounds::Candle(HistoryBounds {
                    interval_minutes: query.interval.minutes(),
                    start_ms: query.start_ms,
                    end_exclusive_ms: query.end_exclusive_ms,
                    end_inclusive_ms: inclusive_end,
                    limit: query.limit,
                    attempt,
                })),
            )
            .await?;
        let envelope: Envelope =
            serde_json::from_slice(&raw.body).map_err(|_| Error::MarketDecode)?;
        if envelope.ret_code != 0 {
            return Err(Error::MarketApi(envelope.ret_code));
        }
        let result = envelope.result.ok_or(Error::MarketDecode)?;
        let list: HistoryList =
            serde_json::from_str(result.get()).map_err(|_| Error::MarketDecode)?;
        if !list.next_page_cursor.is_empty() || list.list.len() > usize::from(query.limit) {
            return Err(Error::InvalidHistoryPage);
        }
        let bars = list
            .list
            .iter()
            .map(|row| decode_bar(row, query.kind))
            .collect::<Result<_, _>>()?;
        Ok(Page {
            category: list.category,
            symbol: list.symbol,
            stamp: Stamp {
                effective_at_ms: envelope.time.ok_or(Error::MarketDecode)?,
                available_at_ms: raw.received_at_ms,
                raw_sha256: raw.raw_sha256,
                receipt: raw.receipt,
            },
            bars,
        })
    }
}

#[async_trait::async_trait]
impl<C: Fn() -> u64 + Send + Sync> Source for PublicSource<'_, C> {
    fn now_ms(&self) -> Result<u64, Error> {
        self.history_now_ms()
    }

    async fn page(&self, query: PageRequest<'_>) -> Result<Page, Error> {
        for attempt in 1..=3u8 {
            let delay = match attempt {
                1 => 200,
                2 => 1000,
                _ => 2000,
            };
            tokio::time::sleep(Duration::from_millis(delay)).await;
            match self.history_page(query, attempt).await {
                Err(error) if attempt < 3 && retryable(&error) => continue,
                result => return result,
            }
        }
        Err(Error::MarketTransport)
    }
}
