use super::Command;
use crate::{
    Error,
    simulation::{
        entity::candle_history::{Candle, CandleKind, HistoryReport, PageEvidence},
        port::history::{PageRequest, Source},
    },
};
use std::collections::{BTreeMap, btree_map::Entry};

const MAX_BARS: u64 = 100_000;
const MAX_PAGES: u64 = 128;

pub(crate) struct Handler<S> {
    source: S,
}

impl<S: Source> Handler<S> {
    pub(crate) fn new(source: S) -> Self {
        Self { source }
    }

    pub(crate) async fn handle(&self, command: Command<'_>) -> Result<HistoryReport, Error> {
        if !matches!(command.symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        let step = command.interval.milliseconds();
        let initial_now = self.source.now_ms()?;
        if command.start_ms == 0
            || command.end_ms <= command.start_ms
            || !command.start_ms.is_multiple_of(step)
            || !command.end_ms.is_multiple_of(step)
            || !(2..=1000).contains(&command.page_size)
        {
            return Err(Error::InvalidHistoryRange);
        }
        if command.end_ms > initial_now {
            return Err(Error::UnclosedHistory);
        }
        let bars = (command.end_ms - command.start_ms) / step;
        let pages = (bars - 1).div_ceil(u64::from(command.page_size - 1)).max(1);
        if bars > MAX_BARS || pages > MAX_PAGES {
            return Err(Error::InvalidHistoryRange);
        }
        let mut evidence = Vec::new();
        let mut contract = Vec::new();
        let mut mark = Vec::new();
        let mut last_receipt = initial_now;
        let mut last_response = 0;
        for kind in [CandleKind::Contract, CandleKind::Mark] {
            let mut history: BTreeMap<u64, Candle> = BTreeMap::new();
            let mut end = command.end_ms;
            loop {
                let start = command
                    .start_ms
                    .max(end.saturating_sub(u64::from(command.page_size) * step));
                let limit =
                    u16::try_from((end - start) / step).map_err(|_| Error::InvalidHistoryRange)?;
                let page = self
                    .source
                    .page(PageRequest {
                        symbol: command.symbol,
                        kind,
                        interval: command.interval,
                        start_ms: start,
                        end_exclusive_ms: end,
                        limit,
                    })
                    .await?;
                if page.category != "linear" || page.symbol != command.symbol {
                    return Err(Error::InvalidHistoryPage);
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
                if page.bars.len() > usize::from(limit) {
                    return Err(Error::InvalidHistoryPage);
                }
                let mut by_start = BTreeMap::new();
                for row in page.bars {
                    if row.start_ms < start
                        || row.start_ms >= end
                        || !row.start_ms.is_multiple_of(step)
                        || !row.values.valid(kind)
                    {
                        return Err(Error::InvalidHistoryPage);
                    }
                    match by_start.entry(row.start_ms) {
                        Entry::Vacant(slot) => {
                            slot.insert(row.values);
                        }
                        Entry::Occupied(slot) if slot.get() == &row.values => {}
                        Entry::Occupied(_) => {
                            return Err(Error::HistoryConflict(kind.label(), row.start_ms));
                        }
                    }
                }
                for index in 0..u64::from(limit) {
                    let at = start + index * step;
                    let values = by_start
                        .remove(&at)
                        .ok_or(Error::HistoryGap(kind.label(), at))?;
                    match history.entry(at) {
                        Entry::Vacant(slot) => {
                            slot.insert(Candle {
                                start_ms: at,
                                effective_at_ms: at + step,
                                available_at_ms: page.stamp.available_at_ms,
                                values,
                                receipt: page.stamp.receipt.clone(),
                            });
                        }
                        Entry::Occupied(slot) if slot.get().values == values => {}
                        Entry::Occupied(_) => return Err(Error::HistoryConflict(kind.label(), at)),
                    }
                }
                evidence.push(PageEvidence {
                    kind,
                    start_ms: start,
                    end_exclusive_ms: end,
                    limit,
                    first_bar_ms: start,
                    last_bar_ms: end - step,
                    rows: usize::from(limit),
                    stamp: page.stamp,
                });
                if start == command.start_ms {
                    break;
                }
                end = start + step;
            }
            if history.len() != usize::try_from(bars).map_err(|_| Error::InvalidHistoryRange)? {
                return Err(Error::InvalidHistoryPage);
            }
            match kind {
                CandleKind::Contract => contract = history.into_values().collect(),
                CandleKind::Mark => mark = history.into_values().collect(),
            }
        }
        let checked_at_ms = self.source.now_ms()?;
        if checked_at_ms < last_receipt {
            return Err(Error::HistoryClock);
        }
        Ok(HistoryReport {
            version: 1,
            symbol: command.symbol.to_owned(),
            interval: command.interval,
            start_ms: command.start_ms,
            end_exclusive_ms: command.end_ms,
            checked_at_ms,
            availability_basis: "rest_receipt_not_historical_arrival",
            contract,
            mark,
            pages: evidence,
        })
    }
}
