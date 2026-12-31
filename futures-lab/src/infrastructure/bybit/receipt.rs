use crate::Error;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Serialize)]
pub(super) struct HistoryBounds {
    pub interval_minutes: u16,
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub end_inclusive_ms: u64,
    pub limit: u16,
    pub attempt: u8,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct FundingBounds {
    pub start_ms: u64,
    pub end_exclusive_ms: u64,
    pub end_inclusive_ms: u64,
    pub limit: u16,
    pub attempt: u8,
}

#[derive(Clone, Copy)]
pub(super) enum RequestBounds {
    Candle(HistoryBounds),
    Funding(FundingBounds),
}

impl RequestBounds {
    pub(super) fn version(self) -> u8 {
        match self {
            Self::Candle(_) => 2,
            Self::Funding(_) => 3,
        }
    }
    pub(super) fn candle(self) -> Option<HistoryBounds> {
        match self {
            Self::Candle(bounds) => Some(bounds),
            Self::Funding(_) => None,
        }
    }
    pub(super) fn funding(self) -> Option<FundingBounds> {
        match self {
            Self::Funding(bounds) => Some(bounds),
            Self::Candle(_) => None,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Receipt<'a> {
    pub version: u8,
    pub endpoint: &'a str,
    pub category: &'static str,
    pub symbol: &'a str,
    pub origin: &'a str,
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) history: Option<HistoryBounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) funding: Option<FundingBounds>,
    pub received_at_ms: u64,
    pub complete: bool,
    pub body_sha256: String,
    pub body: &'a [u8],
}

pub(crate) fn record(directory: &Path, receipt: &Receipt<'_>) -> Result<String, Error> {
    let mut file = tempfile::Builder::new()
        .prefix(".response-")
        .tempfile_in(directory)
        .map_err(|_| Error::MarketArchive)?;
    let name = file
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::MarketArchive)?
        .trim_start_matches('.')
        .to_owned()
        + ".json";
    serde_json::to_writer(&mut file, receipt).map_err(|_| Error::MarketArchive)?;
    file.flush().map_err(|_| Error::MarketArchive)?;
    file.as_file()
        .sync_all()
        .map_err(|_| Error::MarketArchive)?;
    file.persist_noclobber(directory.join(&name))
        .map_err(|_| Error::MarketArchive)?;
    std::fs::File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| Error::MarketArchive)?;
    Ok(name)
}

pub(crate) fn digest(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}
