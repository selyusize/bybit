use super::Command;
use crate::{
    Error,
    simulation::{
        entity::funding_history::{FundingHistory, FundingPageEvidence, SettledFunding},
        port::funding_history::{PageRequest, Source},
    },
};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

const MAX_PAGES: usize = 256;

pub(crate) struct Handler<S> {
    source: S,
}

impl<S: Source> Handler<S> {
    pub(crate) fn new(source: S) -> Self {
        Self { source }
    }

    pub(crate) async fn handle(&self, command: Command<'_>) -> Result<FundingHistory, Error> {
        if !matches!(command.symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        let now = self.source.now_ms()?;
        if command.start_ms == 0
            || command.end_ms <= command.start_ms
            || !(2..=200).contains(&command.page_size)
            || command.end_ms - command.start_ms > 366 * 24 * 60 * 60 * 1000
        {
            return Err(Error::InvalidHistoryRange);
        }
        if command.end_ms > now {
            return Err(Error::UnclosedHistory);
        }
        let mut last_receipt = now;
        let mut last_response = 0;
        let mut pending = vec![(command.start_ms, command.end_ms)];
        let mut pages = Vec::new();
        let mut observed = BTreeMap::<u64, SettledFunding>::new();
        let mut verified = BTreeSet::new();
        while let Some((start, end)) = pending.pop() {
            if pages.len() >= MAX_PAGES {
                return Err(Error::InvalidHistoryRange);
            }
            let page = self
                .source
                .page(PageRequest {
                    symbol: command.symbol,
                    start_ms: start,
                    end_exclusive_ms: end,
                    limit: command.page_size,
                })
                .await?;
            if page.category != "linear" || page.rows.len() > usize::from(command.page_size) {
                return Err(Error::InvalidFundingHistory);
            }
            if page.stamp.effective_at_ms < end
                || page.stamp.effective_at_ms > page.stamp.available_at_ms
            {
                return Err(Error::UnclosedHistory);
            }
            if page.stamp.available_at_ms < last_receipt
                || page.stamp.effective_at_ms < last_response
            {
                return Err(Error::HistoryClock);
            }
            last_receipt = page.stamp.available_at_ms;
            last_response = page.stamp.effective_at_ms;
            let saturated = page.rows.len() == usize::from(command.page_size);
            let mut in_page = BTreeSet::new();
            for row in &page.rows {
                let at = row.settlement_ms;
                if row.symbol != command.symbol
                    || at < start
                    || at >= end
                    || row.rate <= -Decimal::ONE
                    || row.rate >= Decimal::ONE
                {
                    return Err(Error::InvalidFundingHistory);
                }
                if !in_page.insert(at) {
                    return Err(Error::HistoryConflict("funding_duplicate", at));
                }
                match observed.entry(at) {
                    Entry::Vacant(slot) => {
                        slot.insert(SettledFunding {
                            settlement_ms: at,
                            settled_rate: row.rate,
                            available_at_ms: last_receipt,
                            receipt: page.stamp.receipt.clone(),
                        });
                    }
                    Entry::Occupied(slot) if slot.get().settled_rate == row.rate => {}
                    Entry::Occupied(_) => return Err(Error::HistoryConflict("funding", at)),
                }
                if !saturated {
                    verified.insert(at);
                }
            }
            pages.push(FundingPageEvidence {
                start_ms: start,
                end_exclusive_ms: end,
                limit: command.page_size,
                rows: page.rows.len(),
                saturated,
                stamp: page.stamp,
            });
            if saturated {
                let mid = start + (end - start) / 2;
                if mid == start || mid == end {
                    return Err(Error::InvalidFundingHistory);
                }
                pending.push((start, mid));
                pending.push((mid, end));
            }
        }
        for at in observed.keys() {
            if !verified.contains(at) {
                return Err(Error::HistoryGap("funding_page", *at));
            }
        }
        let checked_at_ms = self.source.now_ms()?;
        if checked_at_ms < last_receipt {
            return Err(Error::HistoryClock);
        }
        Ok(FundingHistory {
            version: 1,
            symbol: command.symbol.to_owned(),
            start_ms: command.start_ms,
            end_exclusive_ms: command.end_ms,
            checked_at_ms,
            availability_basis: "rest_receipt_not_historical_arrival",
            records: observed.into_values().collect(),
            pages,
        })
    }
}
