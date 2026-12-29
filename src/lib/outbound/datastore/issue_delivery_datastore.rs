//! The reads behind delivering Issue Emails, from the Issue and Subscription datastores.

use anyhow::Context;
use uuid::Uuid;

use crate::domain::newsletter::entities::id::{
    IssueId, NewsletterId, SubscriberId, SubscriptionId,
};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::issue_datastore::IssueDatastorePort;
use crate::domain::newsletter::ports::issue_delivery_reads::{
    FoundSubscription, IssueDeliveryReadsPort,
};
use crate::domain::newsletter::ports::subscription_datastore::{
    NewsletterSummary, SubscriptionDatastorePort,
};
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::issue_datastore::IssueDatastore;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;

#[derive(Debug, Clone)]
pub struct IssueDeliveryDatastore {
    client: PostgresClient,
    issues: IssueDatastore,
    subscriptions: SubscriptionDatastore,
}

impl IssueDeliveryDatastore {
    pub fn new(client: PostgresClient) -> Self {
        Self {
            issues: IssueDatastore::new(client.clone()),
            subscriptions: SubscriptionDatastore::new(client.clone()),
            client,
        }
    }
}

impl IssueDeliveryReadsPort for IssueDeliveryDatastore {
    async fn find_issue(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
        self.issues.find_by_id(id).await
    }

    async fn find_subscriptions(
        &self,
        ids: &[SubscriptionId],
    ) -> Result<Vec<FoundSubscription>, anyhow::Error> {
        let ids: Vec<Uuid> = ids.iter().map(SubscriptionId::as_uuid).collect();
        let rows = sqlx::query!(
            r#"SELECT s.id, s.newsletter_id, s.status, s.subscribed_at, s.ended_at,
                b.id AS subscriber_id, b.name, b.email,
                COALESCE(
                    (SELECT max(t.created_at) FROM subscription_tokens t WHERE t.subscription_id = s.id),
                    s.subscribed_at
                ) AS "confirmation_requested_at!"
            FROM subscriptions s
            JOIN subscribers b ON b.id = s.subscriber_id
            WHERE s.id = ANY($1)"#,
            &ids,
        )
        .fetch_all(self.client.pool())
        .await
        .with_context(|| format!("failed to look up {} subscriptions", ids.len()))?;

        // Each row on its own, so one corrupt row fails only its own email.
        Ok(rows
            .into_iter()
            .map(|row| {
                let id = SubscriptionId::from(row.id);
                let restored = (|| {
                    Ok::<_, anyhow::Error>(Subscription::restore(
                        id,
                        Subscriber::restore(
                            SubscriberId::from(row.subscriber_id),
                            SubscriberName::new(&row.name).context("invalid subscriber name")?,
                            EmailAddress::new(&row.email).context("invalid email address")?,
                        ),
                        NewsletterId::from(row.newsletter_id),
                        SubscriptionStatus::try_from(row.status.as_str())
                            .context("invalid subscription status")?,
                        row.subscribed_at,
                        row.confirmation_requested_at,
                        row.ended_at,
                    ))
                })();
                match restored {
                    Ok(subscription) => FoundSubscription::Valid(subscription),
                    // The context names the field; the cause could quote the stored value.
                    Err(error) => FoundSubscription::Invalid {
                        id,
                        reason: format!("subscription is stored with an {error}"),
                    },
                }
            })
            .collect())
    }

    async fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
        self.subscriptions.find_newsletter(id).await
    }
}
