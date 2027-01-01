use crate::{Error, simulation::entity::market_snapshot::RiskTier};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const MAX_VERSIONS: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Historical,
    CurrentSnapshot,
    Scenario,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermVersion<T> {
    pub revision: u64,
    pub effective_from_ms: u64,
    pub effective_until_ms: u64,
    pub available_at_ms: u64,
    pub source_ref: String,
    pub evidence: EvidenceKind,
    pub value: T,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeeRates {
    pub maker_rate: Decimal,
    pub taker_rate: Decimal,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FundingInterval {
    pub minutes: u16,
    pub anchor_ms: u64,
}

impl FundingInterval {
    pub(crate) fn first_at_or_after(&self, at: u64) -> Result<u64, Error> {
        let step = u64::from(self.minutes) * 60_000;
        let delta = (self.anchor_ms % step + step - at % step) % step;
        at.checked_add(delta).ok_or(Error::InvalidTerms)
    }

    pub(crate) fn step_ms(&self) -> u64 {
        u64::from(self.minutes) * 60_000
    }
}

#[derive(Debug, Serialize, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RiskSchedule {
    pub tiers: Vec<RiskTier>,
}

impl RiskSchedule {
    fn valid(&self, symbol: &str) -> bool {
        if self.tiers.is_empty() || self.tiers.len() > 256 {
            return false;
        }
        let mut ids = BTreeSet::new();
        let hundred = Decimal::from(100);
        let tolerance = Decimal::new(1, 2);
        for (index, tier) in self.tiers.iter().enumerate() {
            if tier.symbol != symbol
                || tier.id == 0
                || !ids.insert(tier.id)
                || tier.lowest != (index == 0)
                || tier.limit_notional <= Decimal::ZERO
                || tier.maintenance_margin_percent <= Decimal::ZERO
                || tier.initial_margin_percent < tier.maintenance_margin_percent
                || tier.initial_margin_percent > hundred
                || tier.max_leverage < Decimal::ONE
                || tier.maintenance_margin_deduction < Decimal::ZERO
                || (index == 0 && tier.maintenance_margin_deduction != Decimal::ZERO)
            {
                return false;
            }
            if hundred
                .checked_div(tier.max_leverage)
                .and_then(|v| v.checked_sub(tier.initial_margin_percent))
                .is_none_or(|v| v.abs() > tolerance)
            {
                return false;
            }
            if index > 0 {
                let prior = &self.tiers[index - 1];
                if tier.limit_notional <= prior.limit_notional
                    || tier.maintenance_margin_percent < prior.maintenance_margin_percent
                    || tier.initial_margin_percent < prior.initial_margin_percent
                    || tier.max_leverage > prior.max_leverage
                    || tier.maintenance_margin_deduction < prior.maintenance_margin_deduction
                {
                    return false;
                }
                let difference = prior
                    .limit_notional
                    .checked_mul(tier.maintenance_margin_percent - prior.maintenance_margin_percent)
                    .and_then(|v| v.checked_div(hundred))
                    .and_then(|v| v.checked_add(prior.maintenance_margin_deduction))
                    .and_then(|v| v.checked_sub(tier.maintenance_margin_deduction));
                if difference.is_none_or(|v| v.abs() > tolerance) {
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Debug, Serialize)]
pub struct TradingTerms {
    symbol: String,
    fees: Vec<TermVersion<FeeRates>>,
    tiers: Vec<TermVersion<RiskSchedule>>,
    intervals: Vec<TermVersion<FundingInterval>>,
}

fn append<T>(series: &mut Vec<TermVersion<T>>, item: TermVersion<T>) -> Result<(), Error> {
    if series.len() >= MAX_VERSIONS
        || item.revision == 0
        || item.effective_from_ms == 0
        || item.effective_from_ms >= item.effective_until_ms
        || item.available_at_ms == 0
        || item.source_ref.trim().is_empty()
        || item.source_ref.len() > 512
        || series.last().is_some_and(|prior| {
            item.revision <= prior.revision || item.available_at_ms < prior.available_at_ms
        })
    {
        return Err(Error::InvalidTerms);
    }
    series.push(item);
    Ok(())
}

fn resolve<T>(series: &[TermVersion<T>], at: u64, as_of: u64) -> Option<&TermVersion<T>> {
    series.iter().rev().find(|row| {
        row.available_at_ms <= as_of && row.effective_from_ms <= at && at < row.effective_until_ms
    })
}

fn points<T>(
    series: &[TermVersion<T>],
    start: u64,
    end: u64,
    as_of: u64,
    output: &mut BTreeSet<u64>,
) {
    for row in series.iter().filter(|row| row.available_at_ms <= as_of) {
        for at in [row.effective_from_ms, row.effective_until_ms] {
            if start < at && at < end {
                output.insert(at);
            }
        }
    }
}

impl TradingTerms {
    pub fn new(symbol: &str) -> Result<Self, Error> {
        if !matches!(symbol, "BTCUSDT" | "ETHUSDT") {
            return Err(Error::UnknownInstrument);
        }
        Ok(Self {
            symbol: symbol.to_owned(),
            fees: Vec::new(),
            tiers: Vec::new(),
            intervals: Vec::new(),
        })
    }

    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    pub fn append_fee(&mut self, version: TermVersion<FeeRates>) -> Result<(), Error> {
        if version.value.maker_rate <= -Decimal::ONE
            || version.value.maker_rate >= Decimal::ONE
            || version.value.taker_rate < Decimal::ZERO
            || version.value.taker_rate >= Decimal::ONE
        {
            return Err(Error::InvalidTerms);
        }
        append(&mut self.fees, version)
    }

    pub fn append_tier(&mut self, version: TermVersion<RiskSchedule>) -> Result<(), Error> {
        if !version.value.valid(&self.symbol) {
            return Err(Error::InvalidTerms);
        }
        append(&mut self.tiers, version)
    }

    pub fn append_interval(&mut self, version: TermVersion<FundingInterval>) -> Result<(), Error> {
        if !(1..=1440).contains(&version.value.minutes)
            || version.value.anchor_ms == 0
            || !version.value.anchor_ms.is_multiple_of(60_000)
        {
            return Err(Error::InvalidTerms);
        }
        append(&mut self.intervals, version)
    }

    pub fn fee_at(&self, at: u64, as_of: u64) -> Option<&TermVersion<FeeRates>> {
        resolve(&self.fees, at, as_of)
    }
    pub fn tier_at(&self, at: u64, as_of: u64) -> Option<&TermVersion<RiskSchedule>> {
        resolve(&self.tiers, at, as_of)
    }
    pub fn interval_at(&self, at: u64, as_of: u64) -> Option<&TermVersion<FundingInterval>> {
        resolve(&self.intervals, at, as_of)
    }

    pub(crate) fn boundaries(&self, start: u64, end: u64, as_of: u64) -> Vec<u64> {
        let mut output = BTreeSet::from([start, end]);
        points(&self.fees, start, end, as_of, &mut output);
        points(&self.tiers, start, end, as_of, &mut output);
        points(&self.intervals, start, end, as_of, &mut output);
        output.into_iter().collect()
    }
}
