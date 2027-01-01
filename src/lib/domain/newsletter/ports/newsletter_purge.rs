use crate::domain::audit::Actor;
use crate::domain::newsletter::entities::id::NewsletterId;
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;

/// What one step of the purge did, in one transaction, to one Newsletter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeStep {
    pub newsletter_id: NewsletterId,
    /// Whether this step purged the Newsletter. Otherwise it was purged before, and this step
    /// went on Closing its Subscriptions.
    pub purged: bool,
    /// The Subscriptions this step Closed.
    pub closed_subscriptions: u64,
}

/// Purges Permanently Deleted Newsletters and Closes their Subscriptions, in chunks, each in its
/// own transaction.
pub trait NewsletterPurgePort: Send + Sync + Clone + 'static {
    /// Takes the next step, or returns `None` when there is nothing to do that no other worker
    /// holds.
    ///
    /// A step MUST pick one Newsletter, in this order, skipping any that another transaction has
    /// locked:
    ///
    /// 1. One already purged that still has Pending or Confirmed Subscriptions. It Closes up to
    ///    `chunk_size` of them and stores a `newsletter.subscriptions_closed` Audit Event.
    /// 2. The Deleted one with the oldest `deleted_at < purgeable_before`, judged under its lock,
    ///    so one that is being Restored is never purged. It purges the Newsletter, Closes up to
    ///    `chunk_size` of its Subscriptions, and stores a `newsletter.purged` Audit Event.
    ///
    /// Purging first means a Newsletter whose Subscriptions are partly Closed can no longer be
    /// Restored, even if the Restore Window is made longer. Each event is by `actor`, and its
    /// `closed_subscriptions` counts what that step Closed.
    fn purge_next(
        &self,
        actor: &Actor,
        purgeable_before: DateTime<Utc>,
        chunk_size: NonZeroU32,
    ) -> impl Future<Output = Result<Option<PurgeStep>, anyhow::Error>> + Send;
}
