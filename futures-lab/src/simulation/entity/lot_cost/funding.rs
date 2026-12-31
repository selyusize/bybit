use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Error,
    simulation::entity::{
        funding_history::SettledFunding,
        trading_terms::{EvidenceKind, TradingTerms},
    },
};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};

const DAY: u64 = 86_400_000;
const HOLD: u64 = 7 * DAY;
const FUZZ: u64 = 5_000;

pub(super) struct FundingPlan {
    pub rate: Decimal,
    pub settlements: usize,
    pub history_count: usize,
    pub history_sha256: Option<String>,
    pub assumed_schedule: bool,
    pub interval_revisions: Vec<u64>,
}

pub(super) struct FundingInput<'a> {
    pub terms: &'a TradingTerms,
    pub now: u64,
    pub current_abs: Decimal,
    pub specification_bound: Decimal,
    pub historical: bool,
    pub history_range: Option<(u64, u64)>,
    pub records: &'a BTreeMap<u64, &'a SettledFunding>,
}

fn expected(
    terms: &TradingTerms,
    start: u64,
    end: u64,
    as_of: u64,
    historical: bool,
) -> Result<(BTreeSet<u64>, Vec<u64>, bool), Error> {
    let current = terms.interval_at(as_of, as_of).ok_or(Error::LotCostTerms)?;
    let mut last_known = current;
    let points = terms.boundaries(start, end, as_of);
    let mut times = BTreeSet::new();
    let mut revisions = BTreeSet::new();
    let mut assumed = false;
    for pair in points.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let interval = if let Some(version) = terms.interval_at(a, as_of) {
            last_known = version;
            if historical && version.evidence != EvidenceKind::Historical {
                return Err(Error::LotCostHistory);
            }
            version
        } else if historical {
            return Err(Error::LotCostHistory);
        } else {
            assumed = true;
            last_known
        };
        revisions.insert(interval.revision);
        let mut at = interval.value.first_at_or_after(a)?;
        while at < b {
            times.insert(at);
            at = at
                .checked_add(interval.value.step_ms())
                .ok_or(Error::Arithmetic)?;
        }
    }
    Ok((times, revisions.into_iter().collect(), assumed))
}

pub(super) fn assess(input: FundingInput<'_>) -> Result<FundingPlan, Error> {
    let mut history_count = 0;
    let mut history_sha256 = None;
    let rate = if input.historical {
        let start = input
            .now
            .checked_sub(30 * DAY)
            .ok_or(Error::LotCostHistory)?;
        if !input
            .history_range
            .is_some_and(|(a, b)| a <= start && b >= input.now)
        {
            return Err(Error::LotCostHistory);
        }
        let (times, _, _) = expected(input.terms, start, input.now, input.now, true)?;
        if times.is_empty() || input.records.range(start..input.now).count() != times.len() {
            return Err(Error::LotCostHistory);
        }
        let mut values = Vec::with_capacity(times.len());
        let mut evidence = Vec::with_capacity(times.len());
        for at in times {
            let row = input.records.get(&at).ok_or(Error::LotCostHistory)?;
            if row.available_at_ms > input.now {
                return Err(Error::LotCostHistory);
            }
            values.push(row.settled_rate.abs());
            evidence.push(*row);
        }
        history_sha256 = Some(hex::encode(Sha256::digest(
            serde_json::to_vec(&evidence).map_err(|_| Error::LotCostHistory)?,
        )));
        values.sort_unstable();
        history_count = values.len();
        let rank = (history_count * 99).div_ceil(100);
        values[rank - 1].max(input.current_abs)
    } else {
        input.specification_bound.max(input.current_abs)
    };
    let from = input.now.checked_sub(FUZZ).ok_or(Error::Arithmetic)?;
    let until = input
        .now
        .checked_add(HOLD)
        .and_then(|v| v.checked_add(FUZZ + 1))
        .ok_or(Error::Arithmetic)?;
    let (times, interval_revisions, assumed_schedule) =
        expected(input.terms, from, until, input.now, false)?;
    Ok(FundingPlan {
        rate,
        settlements: times.len(),
        history_count,
        history_sha256,
        assumed_schedule,
        interval_revisions,
    })
}
