use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::{NewsletterId, SubscriberId, SubscriptionId};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::newsletter::ports::subscription_datastore::{
    EndOutcome, NewsletterSummary, SubscriptionDatastorePort,
};
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::outbox::values::{OutboxMessage, OutboxPayload};
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::audit;
use crate::outbound::datastore::outbox_datastore::insert_outbox_message;
use crate::outbound::outbox::newsletter_codec::JsonNewsletterCodec;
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
///
/// Every write runs in one transaction that first records its [`AuditEvent`] ([`audit::record`], which
/// takes no row locks), so the Change Records of its writes name the Subscriber. Each write then
/// takes its locks in one order: first the Subscription's `newsletters` row
/// `FOR SHARE` (see [`SubscriptionDatastore::lock_newsletter`]), then the Subscriber's
/// `subscribers` row `FOR UPDATE`. Confirm and every ending then lock the `subscriptions` row
/// `FOR UPDATE` and re-read its status. Newsletter writes lock `newsletters` rows `FOR NO KEY UPDATE`
/// first and never touch `subscribers` or `subscriptions`, so no two transactions wait on each
/// other in opposite orders.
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

    /// Records the outbox `message` on `tx`, so it commits with the writes it describes.
    async fn record_message(
        tx: &mut Transaction<'_, Postgres>,
        message: &OutboxMessage<NewsletterOutbox>,
    ) -> Result<(), anyhow::Error> {
        let payload = JsonNewsletterCodec.encode(message.payload());
        insert_outbox_message(
            &mut *tx,
            &message.id(),
            message.payload().kind(),
            message.payload().subject_id(),
            &payload,
        )
        .await
    }

    /// Locks the Newsletter `id`'s row `FOR SHARE` until `tx` ends, and returns its status, or
    /// `None` if there is no such Newsletter. It is the first lock every write takes.
    ///
    /// `FOR SHARE` conflicts with the `FOR NO KEY UPDATE` that every Newsletter write (Publish,
    /// Delete, Restore) takes, so a Subscribe or Confirm write and a change of the Newsletter's
    /// status run one after the other: the status read here holds until `tx` commits. It does not
    /// conflict with other `FOR SHARE` locks, so Subscribes to one Newsletter do not wait on each
    /// other here. A purged Newsletter is Deleted.
    #[tracing::instrument(
        name = "Lock a newsletter row in the database",
        skip_all,
        fields(newsletter_id = %id.as_uuid())
    )]
    async fn lock_newsletter(
        tx: &mut Transaction<'_, Postgres>,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterStatus>, anyhow::Error> {
        let status = sqlx::query_scalar!(
            r#"SELECT status FROM newsletters WHERE id = $1 FOR SHARE"#,
            id.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("failed to lock newsletter {}", id.as_uuid()))?;

        status.as_deref().map(newsletter_status).transpose()
    }

    /// Locks the Subscription's Newsletter (see [`SubscriptionDatastore::lock_newsletter`]) and
    /// refuses unless it is Published: a Draft, Unpublished or Deleted Newsletter takes no new
    /// Subscription. Confirm, Unsubscribe and Removal do not use this, so they stay allowed while
    /// it is Unpublished.
    async fn lock_published_newsletter(
        tx: &mut Transaction<'_, Postgres>,
        subscription: &Subscription,
    ) -> Result<(), SubscribeError> {
        match Self::lock_newsletter(tx, subscription.newsletter_id()).await? {
            Some(NewsletterStatus::Published) => Ok(()),
            status => {
                tracing::debug!(?status, "the newsletter is not published");
                Err(SubscribeError::NewsletterUnavailable)
            }
        }
    }

    /// Locks a Subscriber's row until `tx` ends. Every write that depends on a Subscription's
    /// status takes this lock (Subscribe writes and Confirm), right after the Newsletter's, so
    /// those writes for one Subscriber run one at a time. A Subscriber with no row yet has nothing
    /// to lock.
    #[tracing::instrument(
        name = "Lock a subscriber row in the database",
        skip_all,
        fields(
            subscriber_id = %subscriber.id().as_uuid(),
        )
    )]
    async fn lock_subscriber(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
    ) -> Result<(), anyhow::Error> {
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
    /// one at a time, then reads their latest Subscription to the Newsletter `newsletter_id` (its
    /// id and status) and how many Confirmation Requests they have been sent, to any Newsletter.
    /// A new Subscriber has no row to lock; a concurrent insert of them fails on the unique email
    /// instead.
    #[tracing::instrument(
        name = "Lock and read a subscriber row in the database",
        skip_all,
        fields(
            subscriber_id = %subscriber.id().as_uuid(),
        )
    )]
    async fn lock_and_read(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
        newsletter_id: &NewsletterId,
    ) -> Result<(Option<(Uuid, String)>, usize), anyhow::Error> {
        Self::lock_subscriber(tx, subscriber).await?;

        let latest = sqlx::query!(
            r#"SELECT id, status FROM subscriptions
            WHERE subscriber_id = $1 AND newsletter_id = $2
            ORDER BY subscribed_at DESC, id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
            newsletter_id.as_uuid(),
        )
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| {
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

    /// Inserts a new Subscriber. A returning one (same id) is left as stored: their Subscriber Name
    /// stays the first one they gave.
    #[tracing::instrument(
        name = "Save a new subscriber in the database",
        skip_all,
        fields(
            subscriber_id = %subscriber.id().as_uuid(),
        )
    )]
    async fn save_subscriber(
        tx: &mut Transaction<'_, Postgres>,
        subscriber: &Subscriber,
    ) -> Result<(), SubscribeError> {
        sqlx::query!(
            r#"INSERT INTO subscribers(id, name, email) VALUES ($1, $2, $3)
            ON CONFLICT (id) DO NOTHING"#,
            subscriber.id().as_uuid(),
            subscriber.name().as_ref(),
            subscriber.email().as_ref(),
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            if is_unique_constraint_violation(&e) {
                tracing::debug!("subscriber changed concurrently while saving");
                // Another Subscribe created a Subscriber with this Email Address since we looked.
                SubscribeError::ChangedConcurrently {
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
        Ok(())
    }

    /// Stores `token` for `subscription`, issued with its latest Confirmation Request.
    #[tracing::instrument(
        name = "Save token database",
        skip_all,
        fields(
            subscription_id = %subscription.id().as_uuid(),
        )
    )]
    async fn save_token(
        tx: &mut Transaction<'_, Postgres>,
        subscription: &Subscription,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        sqlx::query!(
            r#"INSERT INTO subscription_tokens(token, subscription_id, created_at) VALUES ($1, $2, $3)"#,
            token.as_ref(),
            subscription.id().as_uuid(),
            subscription.confirmation_requested_at(),
        )
        .execute(&mut **tx)
        .await
        .with_context(|| {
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
        name = "Find a newsletter for subscribing in the database",
        skip_all,
        fields(newsletter_id = %id.as_uuid())
    )]
    async fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT id, name, status FROM newsletters WHERE id = $1"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up newsletter {}", id.as_uuid()))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("newsletter {} is stored with invalid data", row.id);
        Ok(Some(NewsletterSummary {
            id: NewsletterId::from(row.id),
            name: NewsletterName::new(&row.name).with_context(context)?,
            status: newsletter_status(&row.status)?,
            purged: row.status == "purged",
        }))
    }

    #[tracing::instrument(name = "Fetching a subscriber by email", skip_all)]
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

    #[tracing::instrument(
        name = "Find latest subscription for subscriber in the database",
        skip_all,
        fields(
            subscriber_id = %subscriber.id().as_uuid(),
        )
    )]
    async fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
        newsletter_id: &NewsletterId,
    ) -> Result<Option<Subscription>, SubscribeError> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.status, s.subscribed_at, s.ended_at,
                COALESCE(
                    (SELECT max(t.created_at) FROM subscription_tokens t WHERE t.subscription_id = s.id),
                    s.subscribed_at
                ) AS "confirmation_requested_at!"
            FROM subscriptions s
            WHERE s.subscriber_id = $1 AND s.newsletter_id = $2
            ORDER BY s.subscribed_at DESC, s.id DESC
            LIMIT 1"#,
            subscriber.id().as_uuid(),
            newsletter_id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to look up the latest subscription of subscriber {} to newsletter {}",
                subscriber.id().as_uuid(),
                newsletter_id.as_uuid()
            )
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        Ok(Some(Subscription::restore(
            SubscriptionId::from(row.id),
            subscriber.clone(),
            *newsletter_id,
            SubscriptionStatus::try_from(row.status.as_str())
                .with_context(|| format!("subscription {} is stored with invalid data", row.id))?,
            row.subscribed_at,
            row.confirmation_requested_at,
            row.ended_at,
        )))
    }

    #[tracing::instrument(
        name = "Find confirmation requests of subscriber in the database",
        skip_all,
        fields(
            subscriber_id = %subscriber.id().as_uuid(),
        )
    )]
    async fn find_confirmation_requests(
        &self,
        subscriber: &Subscriber,
    ) -> Result<Vec<DateTime<Utc>>, SubscribeError> {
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
            format!(
                "failed to look up the confirmation requests of subscriber {}",
                subscriber.id().as_uuid()
            )
        })?;

        Ok(sent)
    }

    #[tracing::instrument(
        name = "Insert a new subscription in the database",
        skip_all,
        fields(
            subscription_id = %subscription.id().as_uuid(),
            expected_requests = %expected_requests,
        )
    )]
    async fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_latest: Option<&SubscriptionId>,
        expected_requests: usize,
        event: &AuditEvent,
        message: &OutboxMessage<NewsletterOutbox>,
    ) -> Result<(), SubscribeError> {
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Recorded first, so the writes below carry the Subscriber as their actor. It takes no
        // row locks, so it does not disturb the lock order.
        audit::record(&mut tx, event).await?;

        // The first lock: see the lock order on [SubscriptionDatastore].
        Self::lock_published_newsletter(&mut tx, subscription).await?;
        let (latest, sent) =
            Self::lock_and_read(&mut tx, subscriber, subscription.newsletter_id()).await?;
        let latest_id = latest.map(|(id, _)| id);
        if latest_id != expected_latest.map(SubscriptionId::as_uuid) || sent != expected_requests {
            tracing::debug!(sent, expected_requests, "subscriber changed concurrently");
            return Err(SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            });
        }

        Self::save_subscriber(&mut tx, subscriber).await?;

        sqlx::query!(
            r#"INSERT INTO subscriptions(id, subscriber_id, newsletter_id, status, subscribed_at)
            VALUES ($1, $2, $3, $4, $5)"#,
            subscription.id().as_uuid(),
            subscriber.id().as_uuid(),
            subscription.newsletter_id().as_uuid(),
            subscription.status().as_str(),
            subscription.subscribed_at(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to save subscription {}",
                subscription.id().as_uuid()
            )
        })?;

        Self::save_token(&mut tx, subscription, token).await?;
        Self::record_message(&mut tx, message).await?;

        tx.commit()
            .await
            .context("failed to commit the subscription")?;

        Ok(())
    }

    #[tracing::instrument(
        name = "Renew confirmation request of a subscription in the database",
        skip_all,
        fields(
            subscription_id = %subscription.id().as_uuid(),
            expected_requests = %expected_requests,
        )
    )]
    async fn renew_confirmation_request(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_requests: usize,
        event: &AuditEvent,
        message: &OutboxMessage<NewsletterOutbox>,
    ) -> Result<(), SubscribeError> {
        let subscriber = subscription.subscriber();

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Recorded first, so the writes below carry the Subscriber as their actor. It takes no
        // row locks, so it does not disturb the lock order.
        audit::record(&mut tx, event).await?;

        // The first lock: see the lock order on [SubscriptionDatastore].
        Self::lock_published_newsletter(&mut tx, subscription).await?;
        let (latest, sent) =
            Self::lock_and_read(&mut tx, subscriber, subscription.newsletter_id()).await?;
        let pending = SubscriptionStatus::Pending.as_str();
        if latest.as_ref().map(|(id, status)| (*id, status.as_str()))
            != Some((subscription.id().as_uuid(), pending))
            || sent != expected_requests
        {
            tracing::debug!(sent, expected_requests, "subscription changed concurrently");
            return Err(SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            });
        }

        Self::save_token(&mut tx, subscription, token).await?;
        Self::record_message(&mut tx, message).await?;

        tx.commit()
            .await
            .context("failed to commit the confirmation request")?;

        Ok(())
    }

    #[tracing::instrument(name = "Find subscription by token in the database", skip_all)]
    async fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> Result<Option<Subscription>, ConfirmError> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.newsletter_id, s.status, s.subscribed_at, s.ended_at,
                b.id AS subscriber_id, b.name, b.email,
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
            NewsletterId::from(row.newsletter_id),
            SubscriptionStatus::try_from(row.status.as_str()).with_context(context)?,
            row.subscribed_at,
            row.confirmation_requested_at,
            row.ended_at,
        );

        Ok(Some(subscription))
    }

    #[tracing::instrument(
        name = "Update subscription status in the database",
        skip_all,
        fields(
            subscription_id = %subscription.id().as_uuid(),
        )
    )]
    async fn update_subscription_status(
        &self,
        subscription: &Subscription,
        event: &AuditEvent,
    ) -> Result<(), ConfirmError> {
        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Recorded first, so the write below carries the Subscriber as its actor. It takes no row
        // locks, so it does not disturb the lock order.
        audit::record(&mut tx, event).await?;

        // The first lock: see the lock order on [SubscriptionDatastore]. A Deleted Newsletter's
        // Subscriptions stay as they are.
        let newsletter_id = subscription.newsletter_id();
        match Self::lock_newsletter(&mut tx, newsletter_id).await? {
            Some(NewsletterStatus::Deleted) => {
                tracing::debug!("the newsletter is deleted");
                return Err(ConfirmError::NewsletterDeleted);
            }
            Some(_) => {}
            None => {
                return Err(anyhow!(
                    "subscription {} is to newsletter {}, which does not exist",
                    subscription.id().as_uuid(),
                    newsletter_id.as_uuid()
                )
                .into());
            }
        }

        // Wait for any Subscribe write in progress for this Subscriber, so a resend that checked
        // the Subscription was Pending finishes before it becomes Confirmed, never after.
        Self::lock_subscriber(&mut tx, subscription.subscriber()).await?;

        // The last lock. Two Confirms can both have read Pending; the second to get here sees the
        // first's commit and writes nothing, so one Confirm records one event. Returning drops
        // `tx`, which rolls back the audit event recorded above.
        let stored = sqlx::query_scalar!(
            r#"SELECT status FROM subscriptions WHERE id = $1 FOR UPDATE"#,
            subscription.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to lock subscription {}",
                subscription.id().as_uuid()
            )
        })?;
        let Some(stored) = stored else {
            return Err(
                anyhow!("subscription {} is not saved", subscription.id().as_uuid()).into(),
            );
        };
        if stored == subscription.status().as_str() {
            tracing::debug!("the subscription already has that status");
            return Ok(());
        }
        // An Unsubscribe, Removal or purge committed first. Answering Ok here would tell the
        // Subscriber their Subscription is Confirmed. Returning drops `tx`.
        if SubscriptionStatus::try_from(stored.as_str())
            .with_context(|| {
                format!(
                    "subscription {} is stored with an invalid status",
                    subscription.id().as_uuid()
                )
            })?
            .is_ended()
        {
            tracing::debug!("the subscription has ended");
            return Err(ConfirmError::Ended);
        }

        // A Subscription only ever moves from Pending, so the write names it as a second guard.
        let updated = sqlx::query!(
            r#"UPDATE subscriptions SET status = $1, updated_at = now()
            WHERE id = $2 AND status = 'pending'"#,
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
        if updated.rows_affected() != 1 {
            return Err(anyhow!(
                "subscription {} changed while locked",
                subscription.id().as_uuid()
            )
            .into());
        }

        tx.commit()
            .await
            .context("failed to commit the subscription status")?;

        Ok(())
    }

    #[tracing::instrument(
        name = "Find a subscription in the database",
        skip_all,
        fields(subscription_id = %id.as_uuid())
    )]
    async fn find_subscription(
        &self,
        id: &SubscriptionId,
    ) -> Result<Option<Subscription>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.newsletter_id, s.status, s.subscribed_at, s.ended_at,
                b.id AS subscriber_id, b.name, b.email,
                COALESCE(
                    (SELECT max(t.created_at) FROM subscription_tokens t WHERE t.subscription_id = s.id),
                    s.subscribed_at
                ) AS "confirmation_requested_at!"
            FROM subscriptions s
            JOIN subscribers b ON b.id = s.subscriber_id
            WHERE s.id = $1"#,
            id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| format!("failed to look up subscription {}", id.as_uuid()))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("subscription {} is stored with invalid data", row.id);
        Ok(Some(Subscription::restore(
            SubscriptionId::from(row.id),
            Subscriber::restore(
                SubscriberId::from(row.subscriber_id),
                SubscriberName::new(&row.name).with_context(context)?,
                EmailAddress::new(&row.email).with_context(context)?,
            ),
            NewsletterId::from(row.newsletter_id),
            SubscriptionStatus::try_from(row.status.as_str()).with_context(context)?,
            row.subscribed_at,
            row.confirmation_requested_at,
            row.ended_at,
        )))
    }

    #[tracing::instrument(
        name = "Find the latest subscription by email in the database",
        skip_all,
        fields(newsletter_id = %newsletter_id.as_uuid())
    )]
    async fn find_latest_subscription_by_email(
        &self,
        newsletter_id: &NewsletterId,
        email: &EmailAddress,
    ) -> Result<Option<Subscription>, anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.status, s.subscribed_at, s.ended_at,
                b.id AS subscriber_id, b.name, b.email,
                COALESCE(
                    (SELECT max(t.created_at) FROM subscription_tokens t WHERE t.subscription_id = s.id),
                    s.subscribed_at
                ) AS "confirmation_requested_at!"
            FROM subscribers b
            JOIN subscriptions s ON s.subscriber_id = b.id
            WHERE b.email = $1 AND s.newsletter_id = $2
            ORDER BY s.subscribed_at DESC, s.id DESC
            LIMIT 1"#,
            email.as_ref(),
            newsletter_id.as_uuid(),
        )
        .fetch_optional(self.client.pool())
        .await
        .with_context(|| {
            format!(
                "failed to look up the latest subscription to newsletter {} by email address",
                newsletter_id.as_uuid()
            )
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        let context = || format!("subscription {} is stored with invalid data", row.id);
        Ok(Some(Subscription::restore(
            SubscriptionId::from(row.id),
            Subscriber::restore(
                SubscriberId::from(row.subscriber_id),
                SubscriberName::new(&row.name).with_context(context)?,
                EmailAddress::new(&row.email).with_context(context)?,
            ),
            *newsletter_id,
            SubscriptionStatus::try_from(row.status.as_str()).with_context(context)?,
            row.subscribed_at,
            row.confirmation_requested_at,
            row.ended_at,
        )))
    }

    #[tracing::instrument(
        name = "End a subscription in the database",
        skip_all,
        fields(
            subscription_id = %subscription.id().as_uuid(),
            status = %subscription.status(),
        )
    )]
    async fn end_subscription(
        &self,
        subscription: &Subscription,
        event: &AuditEvent,
    ) -> Result<EndOutcome, anyhow::Error> {
        let ended_at = subscription.ended_at().ok_or_else(|| {
            anyhow!(
                "subscription {} is to be stored as {} without an ended time",
                subscription.id().as_uuid(),
                subscription.status()
            )
        })?;

        let mut tx = self
            .client
            .pool()
            .begin()
            .await
            .context("failed to start a transaction")?;

        // Recorded first, so the write below carries the event's actor. It takes no row locks,
        // so it does not disturb the lock order.
        audit::record(&mut tx, event).await?;

        // The first lock: see the lock order on [SubscriptionDatastore]. An ending is allowed
        // whatever the Newsletter's status, so only a missing Newsletter is an error.
        let newsletter_id = subscription.newsletter_id();
        if Self::lock_newsletter(&mut tx, newsletter_id)
            .await?
            .is_none()
        {
            return Err(anyhow!(
                "subscription {} is to newsletter {}, which does not exist",
                subscription.id().as_uuid(),
                newsletter_id.as_uuid()
            ));
        }

        // Wait for any Subscribe write or Confirm in progress for this Subscriber.
        Self::lock_subscriber(&mut tx, subscription.subscriber()).await?;

        // The last lock. An Unsubscribe, Removal or purge that committed while we waited has
        // already ended it: report that ending and return, which drops `tx` and rolls back the
        // audit event recorded above.
        let stored = sqlx::query!(
            r#"SELECT status, ended_at FROM subscriptions WHERE id = $1 FOR UPDATE"#,
            subscription.id().as_uuid(),
        )
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| {
            format!(
                "failed to lock subscription {}",
                subscription.id().as_uuid()
            )
        })?
        .ok_or_else(|| anyhow!("subscription {} is not saved", subscription.id().as_uuid()))?;
        let stored_status =
            SubscriptionStatus::try_from(stored.status.as_str()).with_context(|| {
                format!(
                    "subscription {} is stored with invalid data",
                    subscription.id().as_uuid()
                )
            })?;
        if stored_status.is_ended() {
            let stored_at = stored.ended_at.ok_or_else(|| {
                anyhow!(
                    "subscription {} is stored as {stored_status} without an ended time",
                    subscription.id().as_uuid()
                )
            })?;
            tracing::debug!(%stored_status, "the subscription has already ended");
            return Ok(EndOutcome::AlreadyEnded(stored_status, stored_at));
        }

        // The status guard is a second line behind the lock.
        let updated = sqlx::query!(
            r#"UPDATE subscriptions SET status = $1, ended_at = $2, updated_at = now()
            WHERE id = $3 AND status IN ('pending', 'confirmed')"#,
            subscription.status().as_str(),
            ended_at,
            subscription.id().as_uuid(),
        )
        .execute(&mut *tx)
        .await
        .with_context(|| format!("failed to end subscription {}", subscription.id().as_uuid()))?;
        if updated.rows_affected() != 1 {
            return Err(anyhow!(
                "subscription {} changed while locked",
                subscription.id().as_uuid()
            ));
        }

        tx.commit()
            .await
            .context("failed to commit the ending of the subscription")?;

        Ok(EndOutcome::Ended)
    }
}

/// The domain status of a stored `newsletters.status`. `purged` is a storage detail: a Permanently
/// Deleted Newsletter, which is still Deleted.
fn newsletter_status(stored: &str) -> Result<NewsletterStatus, anyhow::Error> {
    if stored == "purged" {
        return Ok(NewsletterStatus::Deleted);
    }
    NewsletterStatus::try_from(stored).context("a newsletter is stored with an invalid status")
}

fn is_unique_constraint_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db_err) if db_err.is_unique_violation())
}
