use crate::simulation::entity::lot_cost::LotCostRequest;

pub(crate) struct Command<'a> {
    pub input: LotCostRequest<'a>,
}
