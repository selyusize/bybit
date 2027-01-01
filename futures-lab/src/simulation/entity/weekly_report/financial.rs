use super::{EquityRange, LaneEquity};
use crate::{
    Error,
    simulation::entity::screen::{
        ScreenArchiveExitReason, ScreenArchiveMoneyRange, ScreenArchiveOutcomeLane,
    },
};
use rust_decimal::Decimal;
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EquityComponents {
    pub gross_pnl: Decimal,
    pub opening_fee: Decimal,
    pub closing_fee: Decimal,
    pub funding: EquityRange,
}

impl EquityComponents {
    pub(super) fn flat() -> Self {
        Self {
            gross_pnl: Decimal::ZERO,
            opening_fee: Decimal::ZERO,
            closing_fee: Decimal::ZERO,
            funding: EquityRange {
                minimum: Decimal::ZERO,
                maximum: Decimal::ZERO,
            },
        }
    }

    pub(crate) fn matches_equity(
        &self,
        balance: Decimal,
        equity: EquityRange,
    ) -> Result<bool, Error> {
        if self.opening_fee < Decimal::ZERO
            || self.closing_fee < Decimal::ZERO
            || self.funding.minimum > self.funding.maximum
        {
            return Ok(false);
        }
        let net = self
            .gross_pnl
            .checked_sub(self.opening_fee)
            .and_then(|v| v.checked_sub(self.closing_fee))
            .and_then(|v| balance.checked_add(v))
            .ok_or(Error::Arithmetic)?;
        Ok(
            net.checked_add(self.funding.minimum) == Some(equity.minimum)
                && net.checked_add(self.funding.maximum) == Some(equity.maximum),
        )
    }
}

fn valid_range(range: ScreenArchiveMoneyRange) -> bool {
    range.minimum <= range.maximum
}

pub(crate) fn verify_outcome(lane: &ScreenArchiveOutcomeLane, as_of: u64) -> Result<(), Error> {
    if !valid_range(lane.known_funding) {
        return Err(Error::ScreenJournalIntegrity);
    }
    match lane.first_trigger {
        None if lane.paths.is_empty() => {}
        Some(w) if w.start_ms > 0 && w.start_ms < w.end_exclusive_ms && w.start_ms <= as_of => {
            if w.reason == ScreenArchiveExitReason::MarkPath {
                if lane.paths.len() != 2
                    || lane.paths[0].path_order == lane.paths[1].path_order
                    || lane
                        .paths
                        .iter()
                        .any(|p| p.path_order.is_none() || p.mark_reason.is_none())
                {
                    return Err(Error::ScreenJournalIntegrity);
                }
            } else if lane.paths.len() != 1
                || lane.paths[0].path_order.is_some()
                || lane.paths[0].mark_reason.is_some()
            {
                return Err(Error::ScreenJournalIntegrity);
            }
        }
        _ => return Err(Error::ScreenJournalIntegrity),
    }
    let funding_complete = !lane.funding_clock_missing
        && !lane.funding_schedule_truncated
        && !lane.funding_pending
        && lane.unknown_settlements == 0
        && lane.unexpected_relevant == 0;
    for path in &lane.paths {
        let expected = match &path.fee_only_cash {
            Some(cash) => {
                if cash.proxy_exit_price <= Decimal::ZERO
                    || cash.opening_fee < Decimal::ZERO
                    || cash.closing_fee < Decimal::ZERO
                    || cash
                        .gross_pnl
                        .checked_sub(cash.opening_fee)
                        .and_then(|v| v.checked_sub(cash.closing_fee))
                        != Some(cash.pnl_after_fees_before_funding)
                {
                    return Err(Error::ScreenJournalIntegrity);
                }
                if funding_complete {
                    Some(ScreenArchiveMoneyRange {
                        minimum: cash
                            .pnl_after_fees_before_funding
                            .checked_add(lane.known_funding.minimum)
                            .ok_or(Error::Arithmetic)?,
                        maximum: cash
                            .pnl_after_fees_before_funding
                            .checked_add(lane.known_funding.maximum)
                            .ok_or(Error::Arithmetic)?,
                    })
                } else {
                    None
                }
            }
            None => None,
        };
        if path.conditional_pnl != expected {
            return Err(Error::ScreenJournalIntegrity);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SampledDrawdown {
    pub peak_usdt: EquityRange,
    pub maximum_sampled_fraction: EquityRange,
    pub known_observations: u64,
    pub uncertain_observations: u64,
    pub uncertain_resolutions: u64,
    pub observations_after_definite_exhaustion: u64,
    pub possible_exhaustion_at_ms: Option<u64>,
    pub definite_exhaustion_at_ms: Option<u64>,
    pub complete_sampled_curve: bool,
    pub risk_path_verified: bool,
}

pub(super) struct DrawdownState {
    report: SampledDrawdown,
}

fn decline(value: Decimal, peak: Decimal) -> Result<Decimal, Error> {
    Decimal::ONE
        .checked_sub(value.checked_div(peak).ok_or(Error::Arithmetic)?)
        .map(|v| v.max(Decimal::ZERO).normalize())
        .ok_or(Error::Arithmetic)
}

impl DrawdownState {
    pub(super) fn new(balance: Decimal) -> Self {
        Self {
            report: SampledDrawdown {
                peak_usdt: EquityRange {
                    minimum: balance,
                    maximum: balance,
                },
                maximum_sampled_fraction: EquityRange {
                    minimum: Decimal::ZERO,
                    maximum: Decimal::ZERO,
                },
                known_observations: 0,
                uncertain_observations: 0,
                uncertain_resolutions: 0,
                observations_after_definite_exhaustion: 0,
                possible_exhaustion_at_ms: None,
                definite_exhaustion_at_ms: None,
                complete_sampled_curve: true,
                risk_path_verified: false,
            },
        }
    }

    pub(super) fn observe(
        &mut self,
        at: u64,
        lane: &LaneEquity,
        uncertain: bool,
    ) -> Result<(), Error> {
        if uncertain || lane.equity.is_none() {
            self.report.uncertain_observations += 1;
            self.report.complete_sampled_curve = false;
        }
        if self.report.definite_exhaustion_at_ms.is_some() {
            self.report.observations_after_definite_exhaustion += 1;
            self.report.complete_sampled_curve = false;
            return Ok(());
        }
        let Some(value) = lane.equity else {
            return Ok(());
        };
        self.report.known_observations += 1;
        let peak = &mut self.report.peak_usdt;
        peak.minimum = peak.minimum.max(value.minimum);
        peak.maximum = peak.maximum.max(value.maximum);
        let minimum = decline(value.maximum, peak.minimum)?;
        let maximum = decline(value.minimum, peak.maximum)?;
        let worst = &mut self.report.maximum_sampled_fraction;
        worst.minimum = worst.minimum.max(minimum);
        worst.maximum = worst.maximum.max(maximum);
        if value.minimum <= Decimal::ZERO {
            self.report.possible_exhaustion_at_ms.get_or_insert(at);
            self.report.complete_sampled_curve = false;
        }
        if value.maximum <= Decimal::ZERO {
            self.report.definite_exhaustion_at_ms.get_or_insert(at);
        }
        Ok(())
    }

    pub(super) fn uncertain_resolution(&mut self) {
        self.report.uncertain_resolutions += 1;
        self.report.complete_sampled_curve = false;
    }

    pub(super) fn possibly_exhausted(&self) -> bool {
        self.report.possible_exhaustion_at_ms.is_some()
    }

    pub(super) fn finish(mut self, unresolved_current: bool) -> SampledDrawdown {
        self.report.complete_sampled_curve &= !unresolved_current;
        self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lane(min: i64, max: i64) -> LaneEquity {
        LaneEquity {
            equity: Some(EquityRange {
                minimum: Decimal::from(min),
                maximum: Decimal::from(max),
            }),
            unknown: None,
            components: None,
            conditional_outcome: None,
        }
    }

    #[test]
    fn drawdown_envelopes_use_known_sampled_peaks_and_keep_gaps() {
        let mut d = DrawdownState::new(Decimal::from(100));
        d.observe(1, &lane(110, 120), false).unwrap();
        d.observe(
            2,
            &LaneEquity {
                equity: None,
                unknown: Some("missing".into()),
                components: None,
                conditional_outcome: None,
            },
            false,
        )
        .unwrap();
        d.observe(3, &lane(80, 90), false).unwrap();
        let r = d.finish(false);
        assert_eq!(
            r.maximum_sampled_fraction.minimum,
            Decimal::ONE - Decimal::from(90) / Decimal::from(110)
        );
        assert_eq!(
            r.maximum_sampled_fraction.maximum,
            Decimal::ONE - Decimal::from(80) / Decimal::from(120)
        );
        assert_eq!(r.uncertain_observations, 1);
        assert!(!r.complete_sampled_curve);
        assert!(!r.risk_path_verified);
    }

    #[test]
    fn definite_exhaustion_stops_path_and_is_not_erased_by_later_samples() {
        let mut d = DrawdownState::new(Decimal::from(100));
        d.observe(1, &lane(-1, 5), false).unwrap();
        assert!(d.possibly_exhausted());
        d.observe(2, &lane(-5, 0), false).unwrap();
        d.observe(3, &lane(200, 300), false).unwrap();
        let r = d.finish(false);
        assert_eq!(r.possible_exhaustion_at_ms, Some(1));
        assert_eq!(r.definite_exhaustion_at_ms, Some(2));
        assert_eq!(r.observations_after_definite_exhaustion, 1);
        assert_eq!(r.peak_usdt.maximum, Decimal::from(100));
        assert_eq!(r.maximum_sampled_fraction.maximum, Decimal::new(105, 2));
        assert!(!r.complete_sampled_curve);
    }
}
