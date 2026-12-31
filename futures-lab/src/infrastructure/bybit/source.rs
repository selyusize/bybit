use super::{
    receipt::{Receipt, RequestBounds, digest, record},
    wire::{Envelope, List, RiskWire, SpecWire, TickerWire},
};
use crate::{
    Error,
    simulation::{
        entity::market_snapshot::{MarketInput, Observed, Stamp},
        port::public_market::Source,
    },
};
use reqwest::{Client, Url};
use serde::de::DeserializeOwned;
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const MAX_RESPONSE: usize = 1024 * 1024;

pub(super) struct RawResponse {
    pub body: Vec<u8>,
    pub received_at_ms: u64,
    pub raw_sha256: String,
    pub receipt: String,
}

pub(crate) struct PublicSource<'a, C> {
    client: Client,
    origin: Url,
    archive_dir: &'a Path,
    clock: C,
    last_history_clock: AtomicU64,
}

impl<'a, C: Fn() -> u64 + Send + Sync> PublicSource<'a, C> {
    pub(crate) fn new(origin: &str, archive_dir: &'a Path, clock: C) -> Result<Self, Error> {
        let origin = Url::parse(origin).map_err(|_| Error::MarketEndpoint)?;
        let public = origin.scheme() == "https"
            && origin.host_str() == Some("api.bybit.com")
            && origin.port().is_none();
        let fixture = origin.scheme() == "http"
            && origin.host_str() == Some("127.0.0.1")
            && origin.port().is_some();
        if !(public || fixture)
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
            || origin.password().is_some()
        {
            return Err(Error::MarketEndpoint);
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| Error::MarketTransport)?;
        Ok(Self {
            client,
            origin,
            archive_dir,
            clock,
            last_history_clock: AtomicU64::new(0),
        })
    }

    pub(super) fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    pub(super) fn history_now_ms(&self) -> Result<u64, Error> {
        let at = self.now_ms();
        self.check_history_clock(at)?;
        Ok(at)
    }

    fn check_history_clock(&self, at: u64) -> Result<(), Error> {
        if at == 0 || at < self.last_history_clock.fetch_max(at, Ordering::Relaxed) {
            return Err(Error::HistoryClock);
        }
        Ok(())
    }

    pub(super) async fn get(
        &self,
        endpoint: &str,
        symbol: &str,
        query: &[(&str, &str)],
        history: Option<RequestBounds>,
    ) -> Result<RawResponse, Error> {
        let url = self
            .origin
            .join(endpoint)
            .map_err(|_| Error::MarketEndpoint)?;
        let requested_at_ms = history.map(|_| self.history_now_ms()).transpose()?;
        let reply = self.client.get(url).query(query).send().await;
        let mut response = match reply {
            Ok(response) => response,
            Err(_) => {
                if history.is_some() {
                    let received_at_ms = self.now_ms();
                    record(
                        self.archive_dir,
                        &Receipt {
                            version: history.map_or(1, RequestBounds::version),
                            endpoint,
                            category: "linear",
                            symbol,
                            origin: self.origin.as_str(),
                            status: None,
                            requested_at_ms,
                            history: history.and_then(RequestBounds::candle),
                            funding: history.and_then(RequestBounds::funding),
                            received_at_ms,
                            complete: false,
                            body_sha256: digest(&[]),
                            body: &[],
                        },
                    )?;
                    self.check_history_clock(received_at_ms)?;
                }
                return Err(Error::MarketTransport);
            }
        };
        let status = response.status();
        let mut body = Vec::new();
        let mut complete = true;
        let mut oversize = false;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) if chunk.len() <= MAX_RESPONSE - body.len() => {
                    body.extend_from_slice(&chunk)
                }
                Ok(Some(chunk)) => {
                    body.extend_from_slice(&chunk[..MAX_RESPONSE - body.len()]);
                    complete = false;
                    oversize = true;
                    break;
                }
                Ok(None) => break,
                Err(_) => {
                    complete = false;
                    break;
                }
            }
        }
        let received_at_ms = self.now_ms();
        let raw_sha256 = digest(&body);
        let receipt = record(
            self.archive_dir,
            &Receipt {
                version: history.map_or(1, RequestBounds::version),
                endpoint,
                category: "linear",
                symbol,
                origin: self.origin.as_str(),
                status: Some(status.as_u16()),
                requested_at_ms,
                history: history.and_then(RequestBounds::candle),
                funding: history.and_then(RequestBounds::funding),
                received_at_ms,
                complete,
                body_sha256: raw_sha256.clone(),
                body: &body,
            },
        )?;
        if history.is_some() {
            self.check_history_clock(received_at_ms)?;
            if !status.is_success() {
                return Err(Error::MarketHttp(status.as_u16()));
            }
        }
        if oversize {
            return Err(Error::MarketResponseTooLarge);
        }
        if !complete {
            return Err(Error::MarketTransport);
        }
        if !status.is_success() {
            return Err(Error::MarketHttp(status.as_u16()));
        }
        Ok(RawResponse {
            body,
            received_at_ms,
            raw_sha256,
            receipt,
        })
    }

    async fn request<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        symbol: &str,
    ) -> Result<Observed<Vec<T>>, Error> {
        let RawResponse {
            body,
            received_at_ms,
            raw_sha256,
            receipt,
        } = self
            .get(
                endpoint,
                symbol,
                &[("category", "linear"), ("symbol", symbol)],
                None,
            )
            .await?;
        let envelope: Envelope = serde_json::from_slice(&body).map_err(|_| Error::MarketDecode)?;
        if envelope.ret_code != 0 {
            return Err(Error::MarketApi(envelope.ret_code));
        }
        let raw_result = envelope.result.ok_or(Error::MarketDecode)?;
        let list: List<T> =
            serde_json::from_str(raw_result.get()).map_err(|_| Error::MarketDecode)?;
        if !list.next_page_cursor.is_empty() {
            return Err(Error::IncompleteMarket);
        }
        Ok(Observed {
            category: list.category,
            value: list.list,
            stamp: Stamp {
                effective_at_ms: envelope.time.ok_or(Error::MarketDecode)?,
                available_at_ms: received_at_ms,
                raw_sha256,
                receipt,
            },
        })
    }
}

#[async_trait::async_trait]
impl<C: Fn() -> u64 + Send + Sync> Source for PublicSource<'_, C> {
    async fn read(&self, symbol: &str) -> Result<MarketInput, Error> {
        let spec = self
            .request::<SpecWire>("/v5/market/instruments-info", symbol)
            .await?;
        let ticker = self
            .request::<TickerWire>("/v5/market/tickers", symbol)
            .await?;
        let tiers = self
            .request::<RiskWire>("/v5/market/risk-limit", symbol)
            .await?;
        let [spec_value] = <[_; 1]>::try_from(spec.value).map_err(|_| Error::UnknownInstrument)?;
        let [ticker_value] = <[_; 1]>::try_from(ticker.value).map_err(|_| Error::InvalidTicker)?;
        Ok(MarketInput {
            spec: Observed {
                category: spec.category,
                stamp: spec.stamp,
                value: spec_value.try_into()?,
            },
            ticker: Observed {
                category: ticker.category,
                stamp: ticker.stamp,
                value: ticker_value.into(),
            },
            tiers: Observed {
                category: tiers.category,
                stamp: tiers.stamp,
                value: tiers
                    .value
                    .into_iter()
                    .map(TryInto::try_into)
                    .collect::<Result<_, _>>()?,
            },
            checked_at_ms: (self.clock)(),
        })
    }
}
