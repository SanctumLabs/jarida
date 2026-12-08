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

    /// The Subscriptions among `ids` that exist, in any order, in one read.
    fn find_subscriptions(
        &self,
        ids: &[SubscriptionId],
    ) -> impl Future<Output = Result<Vec<Subscription>, anyhow::Error>> + Send;
}
