use crate::{
    Error,
    simulation::entity::{
        candle_history::{Candle, CandleInterval, CandleKind, HistoryReport},
        funding_history::{FundingHistory, SettledFunding},
    },
};
use rust_decimal::Decimal;
use std::collections::BTreeMap;

pub(crate) struct MarketCoverage<'a> {
    pub contract: BTreeMap<u64, &'a Candle>,
    pub mark: BTreeMap<u64, &'a Candle>,
}

pub(crate) fn markets<'a>(
    input: Option<&'a HistoryReport>,
    symbol: &str,
    interval: CandleInterval,
    as_of: u64,
) -> Result<MarketCoverage<'a>, Error> {
    let mut coverage = MarketCoverage {
        contract: BTreeMap::new(),
        mark: BTreeMap::new(),
    };
    if let Some(history) = input {
        let step = interval.milliseconds();
        if history.version != 1
            || history.symbol != symbol
            || history.interval != interval
            || history.start_ms == 0
            || history.start_ms >= history.end_exclusive_ms
            || history.availability_basis != "rest_receipt_not_historical_arrival"
        {
            return Err(Error::InvalidAssessment);
        }
        let mut receipts = BTreeMap::new();
        for page in &history.pages {
            if page.start_ms < history.start_ms
                || page.end_exclusive_ms > history.end_exclusive_ms
                || page.start_ms >= page.end_exclusive_ms
                || page.stamp.effective_at_ms < page.end_exclusive_ms
                || page.stamp.available_at_ms < page.stamp.effective_at_ms
                || page.stamp.available_at_ms > history.checked_at_ms
                || page.stamp.receipt.is_empty()
                || receipts.insert(page.stamp.receipt.as_str(), page).is_some()
            {
                return Err(Error::InvalidAssessment);
            }
        }
        for (kind, bars, index) in [
            (
                CandleKind::Contract,
                &history.contract,
                &mut coverage.contract,
            ),
            (CandleKind::Mark, &history.mark, &mut coverage.mark),
        ] {
            for bar in bars {
                if bar.start_ms < history.start_ms
                    || bar.start_ms >= history.end_exclusive_ms
                    || !bar.start_ms.is_multiple_of(step)
                    || bar.start_ms.checked_add(step) != Some(bar.effective_at_ms)
                    || bar.effective_at_ms > history.end_exclusive_ms
                    || bar.available_at_ms < bar.effective_at_ms
                    || bar.available_at_ms > history.checked_at_ms
                    || bar.receipt.is_empty()
                    || !bar.values.valid(kind)
                {
                    return Err(Error::InvalidAssessment);
                }
                let page = receipts
                    .get(bar.receipt.as_str())
                    .ok_or(Error::InvalidAssessment)?;
                if page.kind != kind
                    || bar.start_ms < page.start_ms
                    || bar.effective_at_ms > page.end_exclusive_ms
                    || bar.available_at_ms != page.stamp.available_at_ms
                {
                    return Err(Error::InvalidAssessment);
                }
                if index.insert(bar.start_ms, bar).is_some() {
                    return Err(Error::InvalidAssessment);
                }
            }
            if history.checked_at_ms > as_of {
                index.clear();
            }
        }
    }
    Ok(coverage)
}

pub(crate) struct FundingCoverage<'a> {
    pub records: BTreeMap<u64, &'a SettledFunding>,
    pub range: Option<(u64, u64)>,
}

pub(crate) fn funding<'a>(
    input: Option<&'a FundingHistory>,
    symbol: &str,
    as_of: u64,
) -> Result<FundingCoverage<'a>, Error> {
    let mut result = FundingCoverage {
        records: BTreeMap::new(),
        range: None,
    };
    if let Some(history) = input {
        if history.version != 1
            || history.symbol != symbol
            || history.start_ms == 0
            || history.start_ms >= history.end_exclusive_ms
            || history.availability_basis != "rest_receipt_not_historical_arrival"
            || history.checked_at_ms < history.end_exclusive_ms
        {
            return Err(Error::InvalidAssessment);
        }
        let mut leaves = Vec::new();
        let mut receipts = BTreeMap::new();
        for page in &history.pages {
            if page.start_ms < history.start_ms
                || page.end_exclusive_ms > history.end_exclusive_ms
                || page.start_ms >= page.end_exclusive_ms
                || !(2..=200).contains(&page.limit)
                || page.rows > usize::from(page.limit)
                || page.saturated != (page.rows == usize::from(page.limit))
                || page.stamp.effective_at_ms < page.end_exclusive_ms
                || page.stamp.available_at_ms < page.stamp.effective_at_ms
                || page.stamp.available_at_ms > history.checked_at_ms
                || page.stamp.receipt.is_empty()
                || receipts.insert(page.stamp.receipt.as_str(), page).is_some()
            {
                return Err(Error::InvalidAssessment);
            }
            if !page.saturated {
                leaves.push(page);
            }
        }
        for row in &history.records {
            if row.settlement_ms < history.start_ms
                || row.settlement_ms >= history.end_exclusive_ms
                || row.settled_rate <= -Decimal::ONE
                || row.settled_rate >= Decimal::ONE
                || row.available_at_ms < row.settlement_ms
                || row.available_at_ms > history.checked_at_ms
                || row.receipt.is_empty()
                || result.records.insert(row.settlement_ms, row).is_some()
            {
                return Err(Error::InvalidAssessment);
            }
        }
        for row in result.records.values() {
            let page = receipts
                .get(row.receipt.as_str())
                .ok_or(Error::InvalidAssessment)?;
            if row.settlement_ms < page.start_ms
                || row.settlement_ms >= page.end_exclusive_ms
                || row.available_at_ms != page.stamp.available_at_ms
            {
                return Err(Error::InvalidAssessment);
            }
        }
        leaves.sort_by_key(|page| page.start_ms);
        let mut cursor = history.start_ms;
        for page in leaves {
            if page.start_ms != cursor
                || result
                    .records
                    .range(page.start_ms..page.end_exclusive_ms)
                    .count()
                    != page.rows
            {
                return Err(Error::InvalidAssessment);
            }
            cursor = page.end_exclusive_ms;
        }
        if cursor != history.end_exclusive_ms {
            return Err(Error::InvalidAssessment);
        }
        if history.checked_at_ms <= as_of {
            result.range = Some((history.start_ms, history.end_exclusive_ms));
        } else {
            result.records.clear();
        }
    }
    Ok(result)
}

pub(crate) fn mark_range(
    mark: &BTreeMap<u64, &Candle>,
    at: u64,
    step: u64,
) -> Option<(Decimal, Decimal, Vec<String>)> {
    let start = at - at % step;
    let current = mark.get(&start)?;
    if at == start {
        let before = mark.get(&start.checked_sub(step)?)?;
        Some((
            current.values.low.min(before.values.low),
            current.values.high.max(before.values.high),
            vec![before.receipt.clone(), current.receipt.clone()],
        ))
    } else {
        Some((
            current.values.low,
            current.values.high,
            vec![current.receipt.clone()],
        ))
    }
}
