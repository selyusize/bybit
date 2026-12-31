use crate::{Error, simulation::entity::market_snapshot::MarketInput};

#[async_trait::async_trait]
pub(crate) trait Source {
    async fn read(&self, symbol: &str) -> Result<MarketInput, Error>;
}
