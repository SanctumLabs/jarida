use crate::domain::newsletter::entities::id::{IssueId, NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;

/// What delivering an Issue Email reads, at send time.
pub trait IssueDeliveryReadsPort: Send + Sync + Clone + 'static {
    fn find_issue(
        &self,
        id: &IssueId,
    ) -> impl Future<Output = Result<Option<Issue>, anyhow::Error>> + Send;

    fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<NewsletterSummary>, anyhow::Error>> + Send;

    /// The Subscriptions among `ids` that exist, in any order, in one read. A stored row that
    /// does not make a valid Subscription comes back as [`FoundSubscription::Invalid`], so it
    /// fails only its own email and not the rest of the batch.
    fn find_subscriptions(
        &self,
        ids: &[SubscriptionId],
    ) -> impl Future<Output = Result<Vec<FoundSubscription>, anyhow::Error>> + Send;
}

/// One Subscription a batch read found.
#[derive(Debug, Clone)]
pub enum FoundSubscription {
    Valid(Subscription),
    /// Stored with data that is not valid; `reason` names the problem, never the data.
    Invalid {
        id: SubscriptionId,
        reason: String,
    },
}
