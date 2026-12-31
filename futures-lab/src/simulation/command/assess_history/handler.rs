use super::{Command, DailyAssessment, HistoryAssessment, MarkBounds, TermGap};
use crate::{
    Error,
    simulation::{entity::trading_terms::EvidenceKind, service::history_coverage},
};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, BTreeSet};

const DAY: u64 = 24 * 60 * 60 * 1000;

pub(crate) struct Handler;

impl Handler {
    pub(crate) fn handle(&self, command: Command<'_>) -> Result<HistoryAssessment, Error> {
        if command.start_ms == 0
            || command.start_ms >= command.end_ms
            || command.end_ms > command.as_of_ms
            || !command.start_ms.is_multiple_of(DAY)
            || !command.end_ms.is_multiple_of(DAY)
            || command.end_ms - command.start_ms > 366 * DAY
            || command.estimates.len() > 100_000
        {
            return Err(Error::InvalidAssessment);
        }
        let symbol = command.terms.symbol();
        let step = command.interval.milliseconds();
        let markets =
            history_coverage::markets(command.candles, symbol, command.interval, command.as_of_ms)?;
        let funding = history_coverage::funding(command.funding, symbol, command.as_of_ms)?;
        let mut estimates = BTreeMap::new();
        for row in command.estimates {
            if row.symbol != symbol
                || row.available_at_ms == 0
                || row.settlement_ms <= row.available_at_ms
                || row.estimated_rate <= -Decimal::ONE
                || row.estimated_rate >= Decimal::ONE
                || row.receipt.is_empty()
            {
                return Err(Error::InvalidAssessment);
            }
            let key = (row.settlement_ms, row.available_at_ms, &row.receipt);
            if estimates
                .insert(key, row.estimated_rate)
                .is_some_and(|prior| prior != row.estimated_rate)
            {
                return Err(Error::InvalidAssessment);
            }
        }
        let mut days = Vec::new();
        for index in 0..(command.end_ms - command.start_ms) / DAY {
            let start = command.start_ms + index * DAY;
            let end = start + DAY;
            let mut day = DailyAssessment {
                day_start_ms: start,
                day_end_exclusive_ms: end,
                missing_contract_bars: Vec::new(),
                missing_mark_bars: Vec::new(),
                fee_missing_ms: 0,
                tier_missing_ms: 0,
                interval_missing_ms: 0,
                late_terms_ms: 0,
                term_gaps: Vec::new(),
                fee_revisions: Vec::new(),
                tier_revisions: Vec::new(),
                interval_revisions: Vec::new(),
                funding_coverage_missing: funding.range.is_none_or(|(a, b)| a > start || b < end),
                missing_settlements: Vec::new(),
                unexpected_settlements: Vec::new(),
                settled_seen: funding.records.range(start..end).count(),
                estimates_seen: estimates
                    .keys()
                    .filter(|(at, available, _)| {
                        start <= *at && *at < end && *available <= command.as_of_ms
                    })
                    .count(),
                mark_bounds: Vec::new(),
                missing_settlement_mark: Vec::new(),
                screening_ready: false,
                terms_point_in_time_ready: false,
                execution_ready: false,
            };
            for i in 0..DAY / step {
                let at = start + i * step;
                if !markets.contract.contains_key(&at) {
                    day.missing_contract_bars.push(at);
                }
                if !markets.mark.contains_key(&at) {
                    day.missing_mark_bars.push(at);
                }
            }
            let mut expected = BTreeSet::new();
            for pair in command
                .terms
                .boundaries(start, end, command.as_of_ms)
                .windows(2)
            {
                let a = pair[0];
                let b = pair[1];
                let duration = b - a;
                let mut late_until = a;
                if let Some(fee) = command.terms.fee_at(a, command.as_of_ms) {
                    day.fee_revisions.push(fee.revision);
                    if fee.evidence == EvidenceKind::Historical {
                        late_until = late_until.max(fee.available_at_ms);
                    } else {
                        day.fee_missing_ms += duration;
                        day.term_gaps.push(TermGap {
                            kind: "fee",
                            start_ms: a,
                            end_exclusive_ms: b,
                            reason: "not_historical",
                        });
                    }
                } else {
                    day.fee_missing_ms += duration;
                    day.term_gaps.push(TermGap {
                        kind: "fee",
                        start_ms: a,
                        end_exclusive_ms: b,
                        reason: "missing",
                    });
                }
                if let Some(tier) = command.terms.tier_at(a, command.as_of_ms) {
                    day.tier_revisions.push(tier.revision);
                    if tier.evidence == EvidenceKind::Historical {
                        late_until = late_until.max(tier.available_at_ms);
                    } else {
                        day.tier_missing_ms += duration;
                        day.term_gaps.push(TermGap {
                            kind: "tier",
                            start_ms: a,
                            end_exclusive_ms: b,
                            reason: "not_historical",
                        });
                    }
                } else {
                    day.tier_missing_ms += duration;
                    day.term_gaps.push(TermGap {
                        kind: "tier",
                        start_ms: a,
                        end_exclusive_ms: b,
                        reason: "missing",
                    });
                }
                if let Some(interval) = command.terms.interval_at(a, command.as_of_ms) {
                    day.interval_revisions.push(interval.revision);
                    if interval.evidence == EvidenceKind::Historical {
                        late_until = late_until.max(interval.available_at_ms);
                        let mut at = interval.value.first_at_or_after(a)?;
                        while at < b {
                            expected.insert(at);
                            at = at
                                .checked_add(interval.value.step_ms())
                                .ok_or(Error::InvalidAssessment)?;
                        }
                    } else {
                        day.interval_missing_ms += duration;
                        day.term_gaps.push(TermGap {
                            kind: "interval",
                            start_ms: a,
                            end_exclusive_ms: b,
                            reason: "not_historical",
                        });
                    }
                } else {
                    day.interval_missing_ms += duration;
                    day.term_gaps.push(TermGap {
                        kind: "interval",
                        start_ms: a,
                        end_exclusive_ms: b,
                        reason: "missing",
                    });
                }
                day.late_terms_ms += late_until.min(b) - a;
            }
            for at in expected {
                if !funding.records.contains_key(&at) {
                    day.missing_settlements.push(at);
                }
            }
            for (&at, _) in funding.records.range(start..end) {
                if let Some(interval) = command.terms.interval_at(at, command.as_of_ms)
                    && interval.evidence == EvidenceKind::Historical
                    && interval.value.first_at_or_after(at)? != at
                {
                    day.unexpected_settlements.push(at);
                }
                match history_coverage::mark_range(&markets.mark, at, step) {
                    Some((lower, upper, receipts)) => day.mark_bounds.push(MarkBounds {
                        settlement_ms: at,
                        lower,
                        upper,
                        receipts,
                    }),
                    None => day.missing_settlement_mark.push(at),
                }
            }
            for revisions in [
                &mut day.fee_revisions,
                &mut day.tier_revisions,
                &mut day.interval_revisions,
            ] {
                revisions.sort_unstable();
                revisions.dedup();
            }
            let known_terms =
                day.fee_missing_ms == 0 && day.tier_missing_ms == 0 && day.interval_missing_ms == 0;
            day.terms_point_in_time_ready = known_terms && day.late_terms_ms == 0;
            day.screening_ready = known_terms
                && day.missing_contract_bars.is_empty()
                && day.missing_mark_bars.is_empty()
                && !day.funding_coverage_missing
                && day.missing_settlements.is_empty()
                && day.unexpected_settlements.is_empty()
                && day.missing_settlement_mark.is_empty();
            days.push(day);
        }
        Ok(HistoryAssessment {
            version: 1,
            symbol: symbol.to_owned(),
            interval: command.interval,
            start_ms: command.start_ms,
            end_exclusive_ms: command.end_ms,
            as_of_ms: command.as_of_ms,
            days,
        })
    }
}
