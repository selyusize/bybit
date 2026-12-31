use super::{
    arithmetic::{add, mul, sub},
    model::{FundingAllocation, FundingAlternative, LedgerEntry, LedgerEvent, PositionSide},
};
use crate::Error;
use rust_decimal::Decimal;
use std::collections::BTreeMap;

pub(super) const INCLUDED_WINDOW_MS: u64 = 5_000;

struct Exposure {
    side: PositionSide,
    quantity: Decimal,
    nominal: Decimal,
    min: Decimal,
    max: Decimal,
    boundary_fills: u64,
}

impl Exposure {
    fn new(side: PositionSide) -> Self {
        Self {
            side,
            quantity: Decimal::ZERO,
            nominal: Decimal::ZERO,
            min: Decimal::ZERO,
            max: Decimal::ZERO,
            boundary_fills: 0,
        }
    }

    fn observe(
        &mut self,
        delta: Decimal,
        effective: u64,
        lower: u64,
        settlement: u64,
    ) -> Result<(), Error> {
        self.quantity = add(self.quantity, delta)?;
        if self.quantity < Decimal::ZERO {
            return Err(Error::LedgerIntegrity);
        }
        if effective <= settlement {
            self.nominal = self.quantity;
        }
        if effective < lower {
            self.min = self.quantity;
            self.max = self.quantity;
        } else {
            self.min = self.min.min(self.quantity);
            self.max = self.max.max(self.quantity);
            self.boundary_fills += 1;
        }
        Ok(())
    }
}

pub(super) fn settlement_allocation(
    entries: &[LedgerEntry],
    epoch: u64,
    settlement: u64,
    rate: Decimal,
    mark: Decimal,
) -> Result<FundingAllocation, Error> {
    let lower = settlement
        .checked_sub(INCLUDED_WINDOW_MS)
        .ok_or(Error::LedgerFunding)?;
    let upper = settlement
        .checked_add(INCLUDED_WINDOW_MS)
        .ok_or(Error::LedgerFunding)?;
    let mut exposures = BTreeMap::new();
    for entry in entries {
        match &entry.row.event {
            LedgerEvent::OpenFill {
                position_epoch,
                side,
                quantity,
                effective_at_ms,
                ..
            } if *effective_at_ms <= upper => {
                exposures
                    .entry(*position_epoch)
                    .or_insert_with(|| Exposure::new(*side))
                    .observe(*quantity, *effective_at_ms, lower, settlement)?;
            }
            LedgerEvent::CloseFill {
                position_epoch,
                quantity,
                effective_at_ms,
                ..
            } if *effective_at_ms <= upper => {
                exposures
                    .get_mut(position_epoch)
                    .ok_or(Error::LedgerIntegrity)?
                    .observe(-*quantity, *effective_at_ms, lower, settlement)?;
            }
            _ => {}
        }
    }
    if !exposures
        .get(&epoch)
        .is_some_and(|exposure| exposure.max > Decimal::ZERO)
    {
        return Err(Error::LedgerFundingPosition);
    }
    let mut alternatives = Vec::new();
    for (position_epoch, exposure) in exposures {
        if exposure.max == Decimal::ZERO {
            continue;
        }
        let signed_rate = match exposure.side {
            PositionSide::Long => -rate,
            PositionSide::Short => rate,
        };
        let cash_if_min_quantity = mul(mul(exposure.min, mark)?, signed_rate)?;
        let cash_if_max_quantity = mul(mul(exposure.max, mark)?, signed_rate)?;
        let (selected_quantity, cash_flow) = if cash_if_min_quantity < cash_if_max_quantity {
            (exposure.min, cash_if_min_quantity)
        } else if cash_if_max_quantity < cash_if_min_quantity {
            (exposure.max, cash_if_max_quantity)
        } else {
            (exposure.nominal, cash_if_min_quantity)
        };
        alternatives.push(FundingAlternative {
            position_epoch,
            side: exposure.side,
            quantity_at_settlement: exposure.nominal,
            min_quantity: exposure.min,
            max_quantity: exposure.max,
            boundary_fills: exposure.boundary_fills,
            cash_if_min_quantity,
            cash_if_max_quantity,
            selected_quantity,
            cash_flow,
        });
    }
    let selected = alternatives
        .iter()
        .min_by_key(|alternative| (alternative.cash_flow, alternative.position_epoch))
        .ok_or(Error::LedgerFundingPosition)?;
    Ok(FundingAllocation {
        position_epoch: selected.position_epoch,
        side: selected.side,
        quantity_at_settlement: selected.quantity_at_settlement,
        min_quantity: selected.min_quantity,
        max_quantity: selected.max_quantity,
        boundary_fills: selected.boundary_fills,
        cash_if_min_quantity: selected.cash_if_min_quantity,
        cash_if_max_quantity: selected.cash_if_max_quantity,
        selected_quantity: selected.selected_quantity,
        cash_flow: selected.cash_flow,
        free_debit: Decimal::ZERO,
        collateral_debit: Decimal::ZERO,
        uncovered_debit: Decimal::ZERO,
        requires_margin_reassessment: false,
        alternatives,
    })
}

pub(super) fn debit(
    allocation: &mut FundingAllocation,
    free: Decimal,
    collateral: Decimal,
) -> Result<(), Error> {
    if allocation.cash_flow < Decimal::ZERO {
        let amount = -allocation.cash_flow;
        allocation.free_debit = amount.min(free.max(Decimal::ZERO));
        let remaining = sub(amount, allocation.free_debit)?;
        allocation.collateral_debit = remaining.min(collateral.max(Decimal::ZERO));
        allocation.uncovered_debit = sub(remaining, allocation.collateral_debit)?;
    }
    Ok(())
}
