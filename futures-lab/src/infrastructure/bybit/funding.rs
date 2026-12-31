use super::{
    history::retryable,
    receipt::{FundingBounds, RequestBounds},
    source::PublicSource,
    wire::Envelope,
};
use crate::{
    Error,
    simulation::{
        entity::{funding_history::FundingRow, market_snapshot::Stamp},
        port::funding_history::{Page, PageRequest, Source},
    },
};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    category: String,
    list: Vec<Row>,
    #[serde(default)]
    next_page_cursor: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    symbol: String,
    funding_rate: String,
    funding_rate_timestamp: String,
}

impl<C: Fn() -> u64 + Send + Sync> PublicSource<'_, C> {
    async fn funding_page(&self, query: PageRequest<'_>, attempt: u8) -> Result<Page, Error> {
        let inclusive_end = query
            .end_exclusive_ms
            .checked_sub(1)
            .ok_or(Error::InvalidHistoryRange)?;
        let start = query.start_ms.to_string();
        let end = inclusive_end.to_string();
        let limit = query.limit.to_string();
        let raw = self
            .get(
                "/v5/market/funding/history",
                query.symbol,
                &[
                    ("category", "linear"),
                    ("symbol", query.symbol),
                    ("startTime", &start),
                    ("endTime", &end),
                    ("limit", &limit),
                ],
                Some(RequestBounds::Funding(FundingBounds {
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
        let list: List = serde_json::from_str(result.get()).map_err(|_| Error::MarketDecode)?;
        if !list.next_page_cursor.is_empty() || list.list.len() > usize::from(query.limit) {
            return Err(Error::InvalidFundingHistory);
        }
        let rows = list
            .list
            .into_iter()
            .map(|row| {
                Ok(FundingRow {
                    symbol: row.symbol,
                    settlement_ms: row
                        .funding_rate_timestamp
                        .parse()
                        .map_err(|_| Error::MarketDecode)?,
                    rate: Decimal::from_str_exact(&row.funding_rate)
                        .map_err(|_| Error::MarketDecode)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Page {
            category: list.category,
            rows,
            stamp: Stamp {
                effective_at_ms: envelope.time.ok_or(Error::MarketDecode)?,
                available_at_ms: raw.received_at_ms,
                raw_sha256: raw.raw_sha256,
                receipt: raw.receipt,
            },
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
            match self.funding_page(query, attempt).await {
                Err(error) if attempt < 3 && retryable(&error) => continue,
                result => return result,
            }
        }
        Err(Error::MarketTransport)
    }
}
