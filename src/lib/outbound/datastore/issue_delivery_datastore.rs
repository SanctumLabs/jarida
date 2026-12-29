//! The reads behind delivering an Issue Email, from the Issue and Subscription datastores.

use crate::domain::newsletter::entities::id::{IssueId, NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::issue_datastore::IssueDatastorePort;
use crate::domain::newsletter::ports::issue_delivery_reads::IssueDeliveryReadsPort;
use crate::domain::newsletter::ports::subscription_datastore::{
    NewsletterSummary, SubscriptionDatastorePort,
};
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::issue_datastore::IssueDatastore;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;

#[derive(Debug, Clone)]
pub struct IssueDeliveryDatastore {
    issues: IssueDatastore,
    subscriptions: SubscriptionDatastore,
}

impl IssueDeliveryDatastore {
    pub fn new(client: PostgresClient) -> Self {
        Self {
            issues: IssueDatastore::new(client.clone()),
            subscriptions: SubscriptionDatastore::new(client),
        }
    }
}

impl IssueDeliveryReadsPort for IssueDeliveryDatastore {
    async fn find_issue(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
        self.issues.find_by_id(id).await
    }

    async fn find_subscription(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<Subscription>, anyhow::Error> {
        self.subscriptions.find_subscription(id).await
    }

    async fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
        self.subscriptions.find_newsletter(id).await
    }
}
