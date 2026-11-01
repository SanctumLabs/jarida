use crate::domain::newsletter::entities::id::{SubscriberId, SubscriptionId};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::outbound::clients::postgres_client::PostgresClient;
use anyhow::{Context, anyhow};

/// A PostgreSQL-backed implementation of the [`SubscriptionDatastorePort`] trait.
///
/// A [`Subscription`] is stored across three tables: its Subscriber in `subscribers`, the
/// Subscription itself in `subscriptions`, and its Confirmation Token in `subscription_tokens`.
/// Writes to all three happen in one transaction. A Subscriber has one row however many
/// Subscriptions they have had.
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
    async fn find_subscriber(
        &self,
        email: &EmailAddress,
    ) -> Result<Option<Subscriber>, SubscribeError> {
        let row = sqlx::query!(
            r#"SELECT id, name, email FROM subscribers WHERE email = $1"#,
            email.as_ref(),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up a subscriber by email address")?;

        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("subscriber {} is stored with invalid data", row.id);
        Ok(Some(Subscriber::restore(
            SubscriberId::from(row.id),
            SubscriberName::new(&row.name).with_context(context)?,
            EmailAddress::new(&row.email).with_context(context)?,
        )))
    }

    async fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
    ) -> Result<Option<Subscription>, SubscribeError> {
        let row = sqlx::query!(
            r#"SELECT id, status, subscribed_at FROM subscriptions
            WHERE subscriber_id = $1
            ORDER BY subscribed_at DESC, id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to look up the latest subscription of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        Ok(Some(Subscription::restore(
            SubscriptionId::from(row.id),
            subscriber.clone(),
            SubscriptionStatus::try_from(row.status.as_str())
                .with_context(|| format!("subscription {} is stored with invalid data", row.id))?,
            row.subscribed_at,
        )))
    }

    async fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_latest: Option<SubscriptionId>,
    ) -> Result<(), SubscribeError> {
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Lock a returning Subscriber's row until commit, so concurrent Subscribes for them run
        // one at a time, then check that nobody added a Subscription since the caller looked. A
        // new Subscriber has no row to lock; a concurrent insert of them fails on the unique
        // email below instead.
        sqlx::query!(
            r#"SELECT id FROM subscribers WHERE id = $1 FOR UPDATE"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("failed to lock subscriber {}", subscriber.id().as_uuid()))?;

        let latest = sqlx::query_scalar!(
            r#"SELECT id FROM subscriptions
            WHERE subscriber_id = $1
            ORDER BY subscribed_at DESC, id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to look up the latest subscription of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        if latest != expected_latest.map(|id| id.as_uuid()) {
            return Err(SubscribeError::Duplicate {
                email: subscriber.email().clone(),
            });
        }

        // A returning Subscriber keeps their id; the name they gave this time replaces the old one.
        sqlx::query!(
            r#"INSERT INTO subscribers(id, name, email) VALUES ($1, $2, $3)
            ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, updated_at = now()"#,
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

        sqlx::query!(
            r#"INSERT INTO subscription_tokens(token, subscription_id) VALUES ($1, $2)"#,
            token.as_ref(),
            subscription.id().as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to save the confirmation token of subscription {}",
                subscription.id().as_uuid()
            )
        })?;

        tx.commit()
            .await
            .context("failed to commit the subscription")?;

        Ok(())
    }

    async fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> Result<Option<Subscription>, ConfirmError> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.status, s.subscribed_at, b.id AS subscriber_id, b.name, b.email
            FROM subscription_tokens t
            JOIN subscriptions s ON s.id = t.subscription_id
            JOIN subscribers b ON b.id = s.subscriber_id
            WHERE t.token = $1"#,
            token.as_ref(),
        )
        .fetch_optional(self.client.pool())
        .await
        .context("failed to look up a confirmation token")?;

        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("subscription {} is stored with invalid data", row.id);
        let subscriber = Subscriber::restore(
            SubscriberId::from(row.subscriber_id),
            SubscriberName::new(&row.name).with_context(context)?,
            EmailAddress::new(&row.email).with_context(context)?,
        );
        let subscription = Subscription::restore(
            SubscriptionId::from(row.id),
            subscriber,
            SubscriptionStatus::try_from(row.status.as_str()).with_context(context)?,
            row.subscribed_at,
        );

        Ok(Some(subscription))
    }

    async fn update_subscription_status(
        &self,
        subscription: &Subscription,
    ) -> Result<(), ConfirmError> {
        sqlx::query!(
            r#"UPDATE subscriptions SET status = $1, updated_at = now() WHERE id = $2"#,
            subscription.status().as_str(),
            subscription.id().as_uuid(),
        )
        .execute(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to update the status of subscription {}",
                subscription.id().as_uuid()
            )
        })?;

        Ok(())
    }
}

fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
