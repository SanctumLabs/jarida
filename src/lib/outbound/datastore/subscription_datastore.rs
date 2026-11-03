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
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// A PostgreSQL-backed implementation of the [`SubscriptionDatastorePort`] trait.
///
/// A [`Subscription`] is stored across three tables: its Subscriber in `subscribers`, the
/// Subscription itself in `subscriptions`, and its Confirmation Token in `subscription_tokens`.
/// Writes happen in one transaction. A Subscriber has one row however many Subscriptions they
/// have had, and a Subscription has one token per Confirmation Request: the newest token's
/// `created_at` is when its latest Confirmation Request went out.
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

    /// Locks a Subscriber's row until `tx` ends. Every write that depends on a Subscription's
    /// status takes this lock first (Subscribe writes and Confirm), so those writes for one
    /// Subscriber run one at a time. A Subscriber with no row yet has nothing to lock.
    #[tracing::instrument(
        name = "Lock a subscriber row in the database",
        skip(tx, subscriber),
        fields(
            subscriber = %subscriber,
        )
    )]
    async fn lock_subscriber(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
    ) -> Result<(), anyhow::Error> {
        tracing::debug!("Locking subscriber: {}", subscriber.id().as_uuid());
        sqlx::query!(
            r#"SELECT id FROM subscribers WHERE id = $1 FOR UPDATE"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("failed to lock subscriber {}", subscriber.id().as_uuid()))?;

        Ok(())
    }

    /// Locks a returning Subscriber's row until `tx` ends, so concurrent Subscribes for them run
    /// one at a time, then reads their latest Subscription's id and status and how many
    /// Confirmation Requests they have been sent. A new Subscriber has no row to lock; a
    /// concurrent insert of them fails on the unique email instead.
    #[tracing::instrument(
        name = "Lock and read a subscriber row in the database",
        skip(tx, subscriber),
        fields(
            subscriber = %subscriber,
        )
    )]
    async fn lock_and_read(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
    ) -> Result<(Option<(Uuid, String)>, usize), anyhow::Error> {
        tracing::debug!(
            "Locking and reading subscriber: {}",
            subscriber.id().as_uuid()
        );
        Self::lock_subscriber(tx, subscriber).await?;

        let latest = sqlx::query!(
            r#"SELECT id, status FROM subscriptions
            WHERE subscriber_id = $1
            ORDER BY subscribed_at DESC, id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| {
            tracing::error!(
                "Failed to look up the latest subscription of subscriber {}",
                subscriber.id().as_uuid()
            );
            format!(
                "failed to look up the latest subscription of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        let sent = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM subscription_tokens t
            JOIN subscriptions s ON s.id = t.subscription_id
            WHERE s.subscriber_id = $1"#,
            subscriber.id().as_uuid(),
        )
        .fetch_one(&mut **tx)
        .await
        .with_context(|| {
            tracing::error!(
                "Failed to count the confirmation requests of subscriber {}",
                subscriber.id().as_uuid()
            );
            format!(
                "failed to count the confirmation requests of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        Ok((
            latest.map(|row| (row.id, row.status)),
            usize::try_from(sent).context("negative confirmation request count")?,
        ))
    }

    /// Inserts a new Subscriber, or gives a returning one (same id) the name they gave this time.
    #[tracing::instrument(
        name = "Save a new subscriber in the database",
        skip(tx, subscriber),
        fields(
            subscriber = %subscriber,
        )
    )]
    async fn save_subscriber(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
    ) -> Result<(), SubscribeError> {
        tracing::info!("Saving subscriber: {}", subscriber.email().as_ref());
        sqlx::query!(
            r#"INSERT INTO subscribers(id, name, email) VALUES ($1, $2, $3)
            ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, updated_at = now()"#,
            subscriber.id().as_uuid(),
            subscriber.name().as_ref(),
            subscriber.email().as_ref(),
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            if is_unique_constraint_violation(&e) {
                tracing::error!(
                    "Subscriber {} has changed concurrently",
                    subscriber.id().as_uuid()
                );
                // Another Subscribe created a Subscriber with this Email Address since we looked.
                SubscribeError::ChangedConcurrently {
                    email: subscriber.email().clone(),
                }
            } else {
                tracing::error!("Failed to save subscriber {}", subscriber.email().as_ref());
                anyhow!(e)
                    .context(format!(
                        "failed to save subscriber {}",
                        subscriber.id().as_uuid()
                    ))
                    .into()
            }
        })?;
        Ok(())
    }

    /// Stores `token` for `subscription`, issued with its latest Confirmation Request.
    #[tracing::instrument(
        name = "Save token database",
        skip(tx, subscription, token),
        fields(
            subscription = %subscription,
        )
    )]
    async fn save_token(
        tx: &mut Transaction<'_, Postgres>,
        subscription: &Subscription,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::info!(
            "Saving token for subscription: {}",
            subscription.id().as_uuid()
        );
        sqlx::query!(
            r#"INSERT INTO subscription_tokens(token, subscription_id, created_at) VALUES ($1, $2, $3)"#,
            token.as_ref(),
            subscription.id().as_uuid(),
            subscription.confirmation_requested_at(),
        )
        .execute(&mut **tx)
        .await
        .with_context(|| {
            tracing::error!("Failed to save a confirmation token of subscription {}", subscription.id().as_uuid());
            format!(
                "failed to save a confirmation token of subscription {}",
                subscription.id().as_uuid()
            )
        })?;
        Ok(())
    }
}

impl SubscriptionDatastorePort for SubscriptionDatastore {
    #[tracing::instrument(
        name = "Fetching a subscriber by email",
        skip(email, self),
        fields(
            email = %email,
        )
    )]
    async fn find_subscriber(
        &self,
        email: &EmailAddress,
    ) -> Result<Option<Subscriber>, SubscribeError> {
        tracing::info!("Fetching subscriber with email: {}", email.as_ref());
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

    #[tracing::instrument(
        name = "Find latest subscription for subscriber in the database",
        skip(subscriber, self),
        fields(
            subscriber = %subscriber,
        )
    )]
    async fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
    ) -> Result<Option<Subscription>, SubscribeError> {
        tracing::info!(
            "Looking up the latest subscription of subscriber {}",
            subscriber.id().as_uuid()
        );
        let row = sqlx::query!(
            r#"SELECT s.id, s.status, s.subscribed_at,
                COALESCE(
                    (SELECT max(t.created_at) FROM subscription_tokens t WHERE t.subscription_id = s.id),
                    s.subscribed_at
                ) AS "confirmation_requested_at!"
            FROM subscriptions s
            WHERE s.subscriber_id = $1
            ORDER BY s.subscribed_at DESC, s.id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| {
            tracing::error!("Failed to look up the latest subscription of subscriber {}", subscriber.id().as_uuid());
            format!(
                "failed to look up the latest subscription of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        tracing::info!("Found latest subscription: {}", row.id);

        Ok(Some(Subscription::restore(
            SubscriptionId::from(row.id),
            subscriber.clone(),
            SubscriptionStatus::try_from(row.status.as_str())
                .with_context(|| format!("subscription {} is stored with invalid data", row.id))?,
            row.subscribed_at,
            row.confirmation_requested_at,
        )))
    }

    #[tracing::instrument(
        name = "Find confirmation requests of subscriber in the database",
        skip(subscriber, self),
        fields(
            subscriber = %subscriber,
        )
    )]
    async fn find_confirmation_requests(
        &self,
        subscriber: &Subscriber,
    ) -> Result<Vec<DateTime<Utc>>, SubscribeError> {
        tracing::info!(
            "Looking up the confirmation requests of subscriber {}",
            subscriber.id().as_uuid()
        );
        let sent = sqlx::query_scalar!(
            r#"SELECT t.created_at FROM subscription_tokens t
            JOIN subscriptions s ON s.id = t.subscription_id
            WHERE s.subscriber_id = $1
            ORDER BY t.created_at"#,
            subscriber.id().as_uuid(),
        )
        .fetch_all(self.client.pool())
        .await
        .with_context(|| {
            tracing::error!(
                "Failed to look up the confirmation requests of subscriber {}",
                subscriber.id().as_uuid()
            );
            format!(
                "failed to look up the confirmation requests of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        Ok(sent)
    }

    #[tracing::instrument(
        name = "Insert a new subscription in the database",
        skip(subscription, token, expected_requests, self),
        fields(
            subscription = %subscription,
            expected_requests = %expected_requests,
        )
    )]
    async fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_requests: usize,
    ) -> Result<(), SubscribeError> {
        tracing::info!(
            "Inserting subscription for subscriber: {}",
            subscription.subscriber().email().as_ref()
        );
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        let (_, sent) = Self::lock_and_read(&mut tx, subscriber).await?;
        if sent != expected_requests {
            tracing::error!(
                "Subscription for subscriber {} has changed concurrently",
                subscriber.email().as_ref()
            );
            return Err(SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            });
        }

        Self::save_subscriber(&mut tx, subscriber).await?;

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

        Self::save_token(&mut tx, subscription, token).await?;

        tx.commit()
            .await
            .context("failed to commit the subscription")?;

        tracing::info!("Saved subscription: {}", subscription.id().as_uuid());

        Ok(())
    }

    #[tracing::instrument(
        name = "Renew confirmation request of a subscription in the database",
        skip(subscription, expected_requests, self),
        fields(
            subscription = %subscription,
            expected_requests = %expected_requests,
        )
    )]
    async fn renew_confirmation_request(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_requests: usize,
    ) -> Result<(), SubscribeError> {
        tracing::info!(
            "Renewing the confirmation request of subscription {}",
            subscription.id().as_uuid()
        );
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        let (latest, sent) = Self::lock_and_read(&mut tx, subscriber).await?;
        let pending = SubscriptionStatus::Pending.as_str();
        if latest.as_ref().map(|(id, status)| (*id, status.as_str()))
            != Some((subscription.id().as_uuid(), pending))
            || sent != expected_requests
        {
            tracing::error!(
                "Failed to renew the confirmation request of subscription {}",
                subscription.id().as_uuid()
            );
            return Err(SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            });
        }

        Self::save_subscriber(&mut tx, subscriber).await?;
        Self::save_token(&mut tx, subscription, token).await?;

        tx.commit()
            .await
            .context("failed to commit the confirmation request")?;

        Ok(())
    }

    #[tracing::instrument(name = "Find subscription by token in the database", skip(token, self))]
    async fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> Result<Option<Subscription>, ConfirmError> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.status, s.subscribed_at, b.id AS subscriber_id, b.name, b.email,
                (SELECT max(l.created_at) FROM subscription_tokens l WHERE l.subscription_id = s.id)
                    AS "confirmation_requested_at!"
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
            row.confirmation_requested_at,
        );

        Ok(Some(subscription))
    }

    #[tracing::instrument(
        name = "Update subscription status in the database",
        skip(subscription, self),
        fields(
            subscription = %subscription,
        )
    )]
    async fn update_subscription_status(
        &self,
        subscription: &Subscription,
    ) -> Result<(), ConfirmError> {
        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Wait for any Subscribe write in progress for this Subscriber, so a resend that checked
        // the Subscription was Pending finishes before it becomes Confirmed, never after.
        Self::lock_subscriber(&mut tx, subscription.subscriber()).await?;

        sqlx::query!(
            r#"UPDATE subscriptions SET status = $1, updated_at = now() WHERE id = $2"#,
            subscription.status().as_str(),
            subscription.id().as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to update the status of subscription {}",
                subscription.id().as_uuid()
            )
        })?;

        tx.commit()
            .await
            .context("failed to commit the subscription status")?;

        Ok(())
    }
}

fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
