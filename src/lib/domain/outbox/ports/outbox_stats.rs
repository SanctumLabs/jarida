use std::future::Future;

use crate::domain::outbox::values::outbox_stats::OutboxStats;

/// Reads how the outbox is doing, for the people who run the service.
pub trait OutboxStatsPort: Send + Sync + Clone + 'static {
    /// The figures now, by the database clock, across every instance.
    fn stats(&self) -> impl Future<Output = Result<OutboxStats, anyhow::Error>> + Send;
}
