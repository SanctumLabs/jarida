use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::outbound::clients::postgres_client::PostgresClient;
use anyhow::{Context, anyhow};

/// A PostgreSQL-backed implementation of the [`SubscriptionDatastorePort`] trait.
///
/// A [`Subscription`] is stored across two tables: its Subscriber in `subscribers` and the
/// Subscription itself in `subscriptions`. Writes to both happen in one transaction.
#[derive(Debug, Clone)]
pub struct SubscriptionDatastore {
    /// Reference to the database client used to communicate with the PostgreSQL database.
    client: PostgresClient,
}

impl SubscriptionDatastore {
    /// Creates a new instance of [`SubscriptionDatastore`].
    ///
    /// # Arguments
    /// * `client` - A configured [`PostgresClient`] instance.
    pub fn new(client: PostgresClient) -> Self {
        Self { client }
    }
}

impl SubscriptionDatastorePort for SubscriptionDatastore {
    async fn insert_subscription(&self, subscription: &Subscription) -> Result<(), SubscribeError> {
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        sqlx::query!(
            r#"INSERT INTO subscribers(id, name, email) VALUES ($1, $2, $3)"#,
            subscriber.id().as_uuid(),
            subscriber.name().as_ref(),
            subscriber.email().as_ref(),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if is_unique_constraint_violation(&e) {
                SubscribeError::Duplicate {
                    email: subscriber.email().clone(),
                }
            } else {
                anyhow!(e)
                    .context(format!(
                        "failed to save subscriber {}",
                        subscriber.id().as_uuid()
                    ))
                    .into()
            }
        })?;

        sqlx::query!(
            r#"INSERT INTO subscriptions(id, subscriber_id, status, subscribed_at) VALUES ($1, $2, $3, $4)"#,
            subscription.id().as_uuid(),
            subscriber.id().as_uuid(),
            subscription.status().as_str(),
            subscription.subscribed_at(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to save subscription {}", subscription.id().as_uuid()))?;

        tx.commit()
            .await
            .context("failed to commit the subscription")?;

        Ok(())
    }
}

fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
