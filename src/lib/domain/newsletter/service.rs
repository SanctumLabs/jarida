/*!
Module `service` provides the canonical implementation of the [SubscriptionServicePort] port. All
subscription-domain logic is defined here.
*/

use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::{
    ConfirmRefused, Subscription, SubscriptionExpired,
};
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::dto::admin_subscription::{
    AdminSubscription, LookupError, RemoveError,
};
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::dto::unsubscribe::{UnsubscribeError, Unsubscribed};
use crate::domain::newsletter::ports::subscription_datastore::{
    EndOutcome, NewsletterSummary, SubscriptionDatastorePort,
};
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::removal_reason::RemovalReason;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
use crate::domain::outbox::values::outbox_message::OutboxMessage;
use anyhow::anyhow;
use chrono::Utc;

/// Canonical implementation of the [SubscriptionServicePort] port, through which the newsletter
/// domain is consumed.
#[derive(Debug, Clone)]
pub struct SubscriptionService<D, T>
where
    D: SubscriptionDatastorePort,
    T: UnsubscribeTokensPort,
{
    datastore: D,
    unsubscribe_tokens: T,
    /// Where an Unsubscribe link points; its Unsubscribe Token is appended as `?token=`.
    unsubscribe_url: String,
    confirmation_window: ConfirmationWindow,
    confirmation_request_limit: ConfirmationRequestLimit,
}

fn may_manage_newsletters(caller: &AuthenticatedAccount) -> bool {
    caller.account.role().is_staff()
}

impl<D, T> SubscriptionService<D, T>
where
    D: SubscriptionDatastorePort,
    T: UnsubscribeTokensPort,
{
    pub fn new(
        datastore: D,
        unsubscribe_tokens: T,
        unsubscribe_url: String,
        confirmation_window: ConfirmationWindow,
        confirmation_request_limit: ConfirmationRequestLimit,
    ) -> Self {
        Self {
            datastore,
            unsubscribe_tokens,
            unsubscribe_url,
            confirmation_window,
            confirmation_request_limit,
        }
    }

    /// The Newsletter `id` as admin operations see it: `None` if it does not exist or was
    /// purged, whatever else its status.
    async fn find_newsletter_for_admins(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
        Ok(self
            .datastore
            .find_newsletter(id)
            .await?
            .filter(|newsletter| !newsletter.purged))
    }

    /// End `subscription` with `ending`, which must be Unsubscribed or Removed, storing `event`
    /// with it, and return the Subscription as it is afterwards.
    ///
    /// A Subscription that has already Ended is returned as it is, with nothing written. If one
    /// ends concurrently after it was read, the datastore answers with the stored ending, which
    /// is final, so it is returned without retrying.
    async fn end(
        &self,
        mut subscription: Subscription,
        ending: SubscriptionStatus,
        event: AuditEvent,
    ) -> Result<Subscription, anyhow::Error> {
        if subscription.status().is_ended() {
            tracing::info!(status = %subscription.status(), "the subscription has already ended");
            return Ok(subscription);
        }
        // Not Ended, and `ending` is an ending status, so `end` cannot refuse here.
        subscription.end(ending, Utc::now()).map_err(|_| {
            anyhow!(
                "subscription {} could not be ended as {ending}",
                subscription.id().as_uuid()
            )
        })?;
        match self
            .datastore
            .end_subscription(&subscription, &event)
            .await?
        {
            EndOutcome::Ended => Ok(subscription),
            EndOutcome::AlreadyEnded(status, ended_at) => {
                tracing::info!(%status, "the subscription ended concurrently");
                Ok(Subscription::restore(
                    *subscription.id(),
                    subscription.subscriber().clone(),
                    *subscription.newsletter_id(),
                    status,
                    *subscription.subscribed_at(),
                    *subscription.confirmation_requested_at(),
                    Some(ended_at),
                ))
            }
        }
    }

    /// The Audit Event of `action` on `subscription`, done by its Subscriber.
    fn event(subscription: &Subscription, action: AuditAction) -> AuditEvent {
        AuditEvent::now(
            Actor::Subscriber(*subscription.subscriber().id()),
            action,
            Resource::subscription(subscription.id()),
        )
    }

    /// The outbox message that owes `subscription`'s Confirmation Request, carrying `token`.
    fn confirmation_request(
        subscription: &Subscription,
        token: &ConfirmationToken,
    ) -> OutboxMessage<NewsletterOutbox> {
        OutboxMessage::new(NewsletterOutbox::ConfirmationRequest {
            subscription_id: *subscription.id(),
            token: token.clone(),
        })
    }

    /// One attempt at Subscribing: record a Confirmation Request for the right Pending
    /// Subscription, in the outbox, with the writes it describes.
    ///
    /// # Errors
    ///
    /// - As [SubscriptionServicePort::subscribe], and [SubscribeError::ChangedConcurrently] when
    ///   a concurrent Subscribe changed what this attempt read.
    #[tracing::instrument(
        name = "Subscribe attempt",
        skip_all,
        fields(subscriber_id = tracing::field::Empty)
    )]
    async fn try_subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        // Only a Published Newsletter accepts Subscribes. The datastore checks again as it writes,
        // in case the Newsletter is Deleted in between.
        let newsletter = self
            .datastore
            .find_newsletter(req.newsletter_id())
            .await?
            .filter(|newsletter| newsletter.status == NewsletterStatus::Published)
            .ok_or(SubscribeError::NewsletterUnavailable)?;

        let token = ConfirmationToken::generate();
        let subscription = match self.datastore.find_subscriber(req.email()).await? {
            None => {
                let subscriber = Subscriber::new(req.name().clone(), req.email().clone());
                let subscription = Subscription::pending(subscriber, newsletter.id);
                // A new Subscriber has no Subscription and has been sent nothing yet.
                let event = Self::event(&subscription, AuditAction::SubscriptionRequested);
                let message = Self::confirmation_request(&subscription, &token);
                self.datastore
                    .insert_subscription(&subscription, &token, None, 0, &event, &message)
                    .await?;
                subscription
            }
            // A known Subscriber keeps the Subscriber Name they first gave, whatever this request
            // says.
            Some(subscriber) => {
                tracing::Span::current().record(
                    "subscriber_id",
                    tracing::field::display(subscriber.id().as_uuid()),
                );
                let latest = self
                    .datastore
                    .find_latest_subscription(&subscriber, &newsletter.id)
                    .await?;
                if latest
                    .as_ref()
                    .is_some_and(|latest| latest.status() == SubscriptionStatus::Confirmed)
                {
                    tracing::info!("subscriber already has a confirmed subscription");
                    return Err(SubscribeError::Duplicate {
                        email: req.email().clone(),
                    });
                }

                // The Confirmation Request Limit counts the requests for every Newsletter.
                let sent = self
                    .datastore
                    .find_confirmation_requests(&subscriber)
                    .await?;
                let now = Utc::now();
                if let Some(retry_at) = self.confirmation_request_limit.next_allowed_at(&sent, &now)
                {
                    tracing::info!(%retry_at, "confirmation request limit reached");
                    return Err(SubscribeError::TooManyConfirmationRequests {
                        email: req.email().clone(),
                        retry_at,
                    });
                }

                // What this attempt read, so the datastore can refuse the write if it changed.
                let latest_id = latest.as_ref().map(|latest| *latest.id());
                match latest {
                    // Still Pending and not Expired: send another Confirmation Request for it.
                    Some(mut latest) if latest.is_current(&now, &self.confirmation_window) => {
                        latest.request_confirmation_again();
                        let event = Self::event(&latest, AuditAction::SubscriptionRequested)
                            .with_detail("resend", "true");
                        let message = Self::confirmation_request(&latest, &token);
                        self.datastore
                            .renew_confirmation_request(
                                &latest,
                                &token,
                                sent.len(),
                                &event,
                                &message,
                            )
                            .await?;
                        latest
                    }
                    // No Current Subscription to this Newsletter: start a new one.
                    _ => {
                        let subscription = Subscription::pending(subscriber, newsletter.id);
                        let event = Self::event(&subscription, AuditAction::SubscriptionRequested);
                        let message = Self::confirmation_request(&subscription, &token);
                        self.datastore
                            .insert_subscription(
                                &subscription,
                                &token,
                                latest_id.as_ref(),
                                sent.len(),
                                &event,
                                &message,
                            )
                            .await?;
                        subscription
                    }
                }
            }
        };

        tracing::info!(
            subscription_id = %subscription.id().as_uuid(),
            "confirmation request recorded"
        );
        // todo: add metrics

        Ok(subscription)
    }
}

impl<D, T> SubscriptionServicePort for SubscriptionService<D, T>
where
    D: SubscriptionDatastorePort,
    T: UnsubscribeTokensPort,
{
    /// The Confirmation Request and its [ConfirmationToken] are persisted, with the outbox message
    /// that owes the email, in one transaction, and the Pending [Subscription] is returned. The
    /// email is sent afterwards, by the outbox relay.
    ///
    /// # Errors
    ///
    /// - [SubscribeError::NewsletterUnavailable] if the Newsletter is not Published.
    /// - [SubscribeError::Duplicate] if the Subscriber already has a Confirmed Subscription to the
    ///   Newsletter.
    /// - [SubscribeError::TooManyConfirmationRequests] if the Confirmation Request Limit is
    ///   reached. Nothing is persisted or recorded.
    /// - [SubscribeError::ChangedConcurrently] if concurrent Subscribes for the Email Address
    ///   won the race twice in a row.
    /// - Propagates any other [SubscribeError] returned by the [SubscriptionDatastorePort].
    #[tracing::instrument(name = "Subscribe", skip_all)]
    async fn subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        // A concurrent Subscribe for the same Email Address (a double-clicked form) can write
        // between this one's read and write. Reading again makes this one a resend of its result.
        match self.try_subscribe(req).await {
            Err(SubscribeError::ChangedConcurrently { .. }) => {
                tracing::info!("changed concurrently, subscribing again");
                self.try_subscribe(req).await
            }
            result => result,
        }
    }

    /// The [Subscription] given the token becomes Confirmed, and its new status is persisted. An
    /// already Confirmed Subscription is returned as it is.
    ///
    /// # Errors
    ///
    /// - [ConfirmError::UnknownToken] if no Subscription was given the token.
    /// - [ConfirmError::NewsletterDeleted] if its Newsletter is Deleted, even when the
    ///   Subscription is already Confirmed. Nothing changes.
    /// - [ConfirmError::Expired] if its Confirmation Window has passed.
    /// - Propagates any [ConfirmError] returned by the [SubscriptionDatastorePort].
    #[tracing::instrument(name = "Confirm", skip_all)]
    async fn confirm(&self, req: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
        let mut subscription = self
            .datastore
            .find_subscription_by_token(req.token())
            .await?
            .ok_or(ConfirmError::UnknownToken)?;

        // The datastore checks again as it writes, in case the Newsletter is Deleted in between.
        let newsletter = self
            .datastore
            .find_newsletter(subscription.newsletter_id())
            .await?
            .ok_or_else(|| {
                anyhow!(
                    "subscription {} is to newsletter {}, which does not exist",
                    subscription.id().as_uuid(),
                    subscription.newsletter_id().as_uuid()
                )
            })?;
        if newsletter.status == NewsletterStatus::Deleted {
            tracing::info!("the subscription's newsletter is deleted");
            return Err(ConfirmError::NewsletterDeleted);
        }

        if subscription.status() == SubscriptionStatus::Confirmed {
            return Ok(subscription);
        }

        subscription
            .confirm(&Utc::now(), &self.confirmation_window)
            .map_err(|refused| match refused {
                ConfirmRefused::Expired { expired_at } => {
                    ConfirmError::Expired(SubscriptionExpired { expired_at })
                }
                ConfirmRefused::Ended => ConfirmError::Ended,
            })?;
        let event = Self::event(&subscription, AuditAction::SubscriptionConfirmed);
        self.datastore
            .update_subscription_status(&subscription, &event)
            .await?;

        Ok(subscription)
    }

    /// # Errors
    ///
    /// - [UnsubscribeError::UnknownToken] if the token does not verify, or names no
    ///   Subscription. Nothing is written.
    /// - [UnsubscribeError::Unknown] if the store fails, or the Subscription's Newsletter is
    ///   missing.
    #[tracing::instrument(name = "Unsubscribe", skip_all)]
    async fn unsubscribe(
        &self,
        token: &UnsubscribeToken,
    ) -> Result<Unsubscribed, UnsubscribeError> {
        if !self.unsubscribe_tokens.verify(token) {
            tracing::info!("the unsubscribe token does not verify");
            return Err(UnsubscribeError::UnknownToken);
        }
        let subscription = self
            .datastore
            .find_subscription(&token.subscription_id())
            .await?
            .ok_or(UnsubscribeError::UnknownToken)?;

        // Any Newsletter status will do: a Subscriber who leaves a Deleted Newsletter must not
        // come back with it on a Restore.
        let newsletter = self
            .datastore
            .find_newsletter(subscription.newsletter_id())
            .await?
            .ok_or_else(|| {
                anyhow!(
                    "subscription {} is to newsletter {}, which does not exist",
                    subscription.id().as_uuid(),
                    subscription.newsletter_id().as_uuid()
                )
            })?;

        let event = Self::event(&subscription, AuditAction::SubscriptionUnsubscribed);
        let ended = self
            .end(subscription, SubscriptionStatus::Unsubscribed, event)
            .await?;

        Ok(Unsubscribed {
            newsletter_id: newsletter.id,
            newsletter_name: newsletter.name,
            status: ended.status(),
        })
    }

    /// # Errors
    ///
    /// - [LookupError::Forbidden] if the caller may not manage Newsletters.
    /// - [LookupError::NotFound] if the Newsletter is unknown or purged, or the Subscriber with
    ///   `email` has no Subscription to it.
    #[tracing::instrument(name = "Look up a subscription", skip_all)]
    async fn lookup(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        email: &EmailAddress,
    ) -> Result<AdminSubscription, LookupError> {
        if !may_manage_newsletters(caller) {
            return Err(LookupError::Forbidden);
        }
        self.find_newsletter_for_admins(newsletter_id)
            .await?
            .ok_or(LookupError::NotFound)?;
        let latest = self
            .datastore
            .find_latest_subscription_by_email(newsletter_id, email)
            .await?
            .ok_or(LookupError::NotFound)?;

        Ok(AdminSubscription::of(
            &latest,
            &Utc::now(),
            &self.confirmation_window,
        ))
    }

    /// # Errors
    ///
    /// - [RemoveError::Forbidden] if the caller may not manage Newsletters.
    /// - [RemoveError::NotFound] if the Newsletter is unknown or purged, or the Subscription is
    ///   unknown or to another Newsletter. Nothing is written.
    #[tracing::instrument(
        name = "Remove a subscription",
        skip_all,
        fields(subscription_id = %subscription_id.as_uuid())
    )]
    async fn remove(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        subscription_id: &SubscriptionId,
        reason: Option<RemovalReason>,
    ) -> Result<AdminSubscription, RemoveError> {
        if !may_manage_newsletters(caller) {
            return Err(RemoveError::Forbidden);
        }
        self.find_newsletter_for_admins(newsletter_id)
            .await?
            .ok_or(RemoveError::NotFound)?;
        let subscription = self
            .datastore
            .find_subscription(subscription_id)
            .await?
            .filter(|subscription| subscription.newsletter_id() == newsletter_id)
            .ok_or(RemoveError::NotFound)?;

        let mut event = AuditEvent::now(
            caller.actor(),
            AuditAction::SubscriptionRemoved,
            Resource::subscription(subscription.id()),
        );
        if let Some(reason) = reason {
            event = event.with_detail("reason", reason.as_ref());
        }
        let ended = self
            .end(subscription, SubscriptionStatus::Removed, event)
            .await?;

        Ok(AdminSubscription::of(
            &ended,
            &Utc::now(),
            &self.confirmation_window,
        ))
    }

    fn unsubscribe_link(&self, subscription: &Subscription) -> String {
        let token = self.unsubscribe_tokens.issue(subscription.id());
        // The URL may already carry a query of its own.
        let separator = if self.unsubscribe_url.contains('?') {
            '&'
        } else {
            '?'
        };
        format!(
            "{}{separator}token={}",
            self.unsubscribe_url,
            token.as_str()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::SubscriptionService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::SessionId;
    use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
    use crate::domain::access::values::{AccountStatus, Role};
    use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::outbox::NewsletterOutbox;
    use crate::domain::newsletter::ports::dto::admin_subscription::{
        AdminSubscriptionStatus, LookupError, RemoveError,
    };
    use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::dto::unsubscribe::UnsubscribeError;
    use crate::domain::newsletter::ports::subscription_datastore::{
        EndOutcome, NewsletterSummary, SubscriptionDatastorePort,
    };
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
    use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::removal_reason::RemovalReason;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
    use crate::domain::outbox::values::outbox_message::OutboxMessage;
    use crate::domain::outbox::values::outbox_payload::OutboxPayload;
    use crate::domain::shared::ids::AccountId;
    use anyhow::anyhow;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_matches, assert_ok};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// Each Confirmation Token's Subscription, and when it was issued.
    type IssuedTokens = HashMap<ConfirmationToken, (SubscriptionId, DateTime<Utc>)>;

    /// In-memory adapter for [SubscriptionDatastorePort]: Newsletters, Subscribers keyed by Email
    /// Address, every Subscription, and the Subscription each Confirmation Token was given.
    #[derive(Debug, Clone, Default)]
    struct InMemorySubscriptionDatastore {
        newsletters: Arc<Mutex<HashMap<NewsletterId, NewsletterSummary>>>,
        subscribers: Arc<Mutex<HashMap<EmailAddress, Subscriber>>>,
        subscriptions: Arc<Mutex<Vec<Subscription>>>,
        tokens: Arc<Mutex<IssuedTokens>>,
        status_updates: Arc<AtomicUsize>,
        /// The Audit Event of every write that succeeded, oldest first.
        events: Arc<Mutex<Vec<AuditEvent>>>,
        /// An ending that a concurrent request commits just before the next
        /// [SubscriptionDatastorePort::end_subscription] takes its lock.
        concurrent_ending: Arc<Mutex<Option<SubscriptionStatus>>>,
        /// The outbox message of every write that succeeded, oldest first.
        outbox: Outbox,
        /// Whether every Subscribe write loses a race with a concurrent Subscribe.
        always_changed: Arc<AtomicBool>,
    }

    impl InMemorySubscriptionDatastore {
        /// Makes every Subscribe write refuse with [SubscribeError::ChangedConcurrently].
        fn fail_writes_as_changed_concurrently(&self) {
            self.always_changed.store(true, Ordering::SeqCst);
        }

        /// Stores a Newsletter called `name` in `status`, and returns its id.
        fn add_newsletter(&self, name: &str, status: NewsletterStatus) -> NewsletterId {
            let id = NewsletterId::new();
            self.newsletters.lock().unwrap().insert(
                id,
                NewsletterSummary {
                    id,
                    name: NewsletterName::new(name).unwrap(),
                    status,
                    purged: false,
                },
            );
            id
        }

        /// Purges the Newsletter `id`, Closing its Pending and Confirmed Subscriptions, as the
        /// Postgres purge does.
        fn purge_newsletter(&self, id: &NewsletterId) {
            let mut newsletters = self.newsletters.lock().unwrap();
            let newsletter = newsletters.get_mut(id).unwrap();
            newsletter.status = NewsletterStatus::Deleted;
            newsletter.purged = true;
            for subscription in self.subscriptions.lock().unwrap().iter_mut() {
                if subscription.newsletter_id() == id {
                    let _ = subscription.end(SubscriptionStatus::Closed, Utc::now());
                }
            }
        }

        /// Makes a concurrent request end the Subscription with `status` between the service's
        /// read and its next [SubscriptionDatastorePort::end_subscription].
        fn end_concurrently_before_next_write(&self, status: SubscriptionStatus) {
            *self.concurrent_ending.lock().unwrap() = Some(status);
        }

        fn set_newsletter_status(&self, id: &NewsletterId, status: NewsletterStatus) {
            self.newsletters.lock().unwrap().get_mut(id).unwrap().status = status;
        }

        /// Whether the Newsletter `id` is stored with `status`.
        fn newsletter_is(&self, id: &NewsletterId, status: NewsletterStatus) -> bool {
            self.newsletters
                .lock()
                .unwrap()
                .get(id)
                .is_some_and(|newsletter| newsletter.status == status)
        }

        /// Every saved Subscription, with its Subscriber as currently stored, oldest first.
        fn saved(&self) -> Vec<Subscription> {
            let subscriptions = self.subscriptions.lock().unwrap().clone();
            let subscribers = self.subscribers.lock().unwrap();
            subscriptions
                .iter()
                .map(|s| with_subscriber(s, &subscribers[s.subscriber().email()]))
                .collect()
        }

        fn saved_tokens(&self) -> HashMap<ConfirmationToken, SubscriptionId> {
            let tokens = self.tokens.lock().unwrap();
            tokens.iter().map(|(t, (id, _))| (t.clone(), *id)).collect()
        }

        /// How many Confirmation Requests `subscriber` has been sent, counted under `tokens`.
        fn requests_sent(
            tokens: &IssuedTokens,
            subscriptions: &[Subscription],
            subscriber: &Subscriber,
        ) -> usize {
            tokens
                .values()
                .filter(|(id, _)| {
                    subscriptions
                        .iter()
                        .any(|s| s.id() == id && s.subscriber().id() == subscriber.id())
                })
                .count()
        }

        fn events(&self) -> Vec<AuditEvent> {
            self.events.lock().unwrap().clone()
        }

        fn status_updates(&self) -> usize {
            self.status_updates.load(Ordering::SeqCst)
        }

        /// Moves every saved Subscription's Subscribed At and every Confirmation Request `hours`
        /// into the past.
        fn backdate(&self, hours: i64) {
            for (_, issued_at) in self.tokens.lock().unwrap().values_mut() {
                *issued_at -= TimeDelta::hours(hours);
            }
            for subscription in self.subscriptions.lock().unwrap().iter_mut() {
                *subscription = Subscription::restore(
                    *subscription.id(),
                    subscription.subscriber().clone(),
                    *subscription.newsletter_id(),
                    subscription.status(),
                    *subscription.subscribed_at() - TimeDelta::hours(hours),
                    *subscription.confirmation_requested_at() - TimeDelta::hours(hours),
                    subscription.ended_at().copied(),
                );
            }
        }
    }

    /// The outbox message that owes `subscription`'s Confirmation Request with `token`.
    fn message_for(
        subscription: &Subscription,
        token: &ConfirmationToken,
    ) -> OutboxMessage<NewsletterOutbox> {
        OutboxMessage::new(NewsletterOutbox::ConfirmationRequest {
            subscription_id: *subscription.id(),
            token: token.clone(),
        })
    }

    /// The Audit Event `action` of `subscription`, by its Subscriber.
    fn event(subscription: &Subscription, action: AuditAction) -> AuditEvent {
        AuditEvent::now(
            Actor::Subscriber(*subscription.subscriber().id()),
            action,
            Resource::subscription(subscription.id()),
        )
    }

    /// `subscription` with `subscriber` as its Subscriber, as a join would return it.
    fn with_subscriber(subscription: &Subscription, subscriber: &Subscriber) -> Subscription {
        Subscription::restore(
            *subscription.id(),
            subscriber.clone(),
            *subscription.newsletter_id(),
            subscription.status(),
            *subscription.subscribed_at(),
            *subscription.confirmation_requested_at(),
            subscription.ended_at().copied(),
        )
    }

    /// The latest of `subscriber`'s Subscriptions to `newsletter_id` in `subscriptions`.
    fn latest_of<'a>(
        subscriptions: &'a [Subscription],
        subscriber: &Subscriber,
        newsletter_id: &NewsletterId,
    ) -> Option<&'a Subscription> {
        subscriptions
            .iter()
            .filter(|s| {
                s.subscriber().id() == subscriber.id() && s.newsletter_id() == newsletter_id
            })
            .max_by_key(|s| *s.subscribed_at())
    }

    impl SubscriptionDatastorePort for InMemorySubscriptionDatastore {
        async fn find_newsletter(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
            Ok(self.newsletters.lock().unwrap().get(id).cloned())
        }

        async fn find_subscriber(
            &self,
            email: &EmailAddress,
        ) -> Result<Option<Subscriber>, SubscribeError> {
            Ok(self.subscribers.lock().unwrap().get(email).cloned())
        }

        async fn find_latest_subscription(
            &self,
            subscriber: &Subscriber,
            newsletter_id: &NewsletterId,
        ) -> Result<Option<Subscription>, SubscribeError> {
            Ok(latest_of(&self.saved(), subscriber, newsletter_id).cloned())
        }

        async fn find_confirmation_requests(
            &self,
            subscriber: &Subscriber,
        ) -> Result<Vec<DateTime<Utc>>, SubscribeError> {
            let subscriptions = self.subscriptions.lock().unwrap();
            let mut sent: Vec<_> = self
                .tokens
                .lock()
                .unwrap()
                .values()
                .filter(|(id, _)| {
                    subscriptions
                        .iter()
                        .any(|s| s.id() == id && s.subscriber().id() == subscriber.id())
                })
                .map(|(_, issued_at)| *issued_at)
                .collect();
            sent.sort();
            Ok(sent)
        }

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
            let changed = || SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            };
            if !self.newsletter_is(subscription.newsletter_id(), NewsletterStatus::Published) {
                return Err(SubscribeError::NewsletterUnavailable);
            }
            if self.always_changed.load(Ordering::SeqCst) {
                return Err(changed());
            }
            // Every lock is held from the check to the insert, so the two are atomic.
            let mut subscribers = self.subscribers.lock().unwrap();
            let mut subscriptions = self.subscriptions.lock().unwrap();
            let mut tokens = self.tokens.lock().unwrap();
            if subscribers
                .get(subscriber.email())
                .is_some_and(|stored| stored.id() != subscriber.id())
            {
                return Err(changed());
            }
            if latest_of(&subscriptions, subscriber, subscription.newsletter_id()).map(|s| s.id())
                != expected_latest
            {
                return Err(changed());
            }
            if Self::requests_sent(&tokens, &subscriptions, subscriber) != expected_requests {
                return Err(changed());
            }
            // An existing Subscriber keeps the name they are stored with.
            subscribers
                .entry(subscriber.email().clone())
                .or_insert_with(|| subscriber.clone());
            subscriptions.push(subscription.clone());
            self.events.lock().unwrap().push(event.clone());
            self.outbox.record(message);
            tokens.insert(
                token.clone(),
                (
                    *subscription.id(),
                    *subscription.confirmation_requested_at(),
                ),
            );
            Ok(())
        }

        async fn renew_confirmation_request(
            &self,
            subscription: &Subscription,
            token: &ConfirmationToken,
            expected_requests: usize,
            event: &AuditEvent,
            message: &OutboxMessage<NewsletterOutbox>,
        ) -> Result<(), SubscribeError> {
            let subscriber = subscription.subscriber();
            if !self.newsletter_is(subscription.newsletter_id(), NewsletterStatus::Published) {
                return Err(SubscribeError::NewsletterUnavailable);
            }
            // Every lock is held from the check to the writes, so the two are atomic.
            let mut subscriptions = self.subscriptions.lock().unwrap();
            let mut tokens = self.tokens.lock().unwrap();
            let still_latest_and_pending =
                latest_of(&subscriptions, subscriber, subscription.newsletter_id()).is_some_and(
                    |s| s.id() == subscription.id() && s.status() == SubscriptionStatus::Pending,
                );
            let unchanged =
                Self::requests_sent(&tokens, &subscriptions, subscriber) == expected_requests;
            if !still_latest_and_pending || !unchanged {
                return Err(SubscribeError::ChangedConcurrently {
                    email: subscriber.email().clone(),
                });
            }
            let saved = subscriptions
                .iter_mut()
                .find(|s| s.id() == subscription.id())
                .unwrap();
            *saved = subscription.clone();
            self.events.lock().unwrap().push(event.clone());
            self.outbox.record(message);
            tokens.insert(
                token.clone(),
                (
                    *subscription.id(),
                    *subscription.confirmation_requested_at(),
                ),
            );
            Ok(())
        }

        async fn find_subscription_by_token(
            &self,
            token: &ConfirmationToken,
        ) -> Result<Option<Subscription>, ConfirmError> {
            let Some((id, _)) = self.tokens.lock().unwrap().get(token).copied() else {
                return Ok(None);
            };
            Ok(self.saved().into_iter().find(|s| *s.id() == id))
        }

        async fn update_subscription_status(
            &self,
            subscription: &Subscription,
            event: &AuditEvent,
        ) -> Result<(), ConfirmError> {
            if self.newsletter_is(subscription.newsletter_id(), NewsletterStatus::Deleted) {
                return Err(ConfirmError::NewsletterDeleted);
            }
            let mut subscriptions = self.subscriptions.lock().unwrap();
            let saved = subscriptions
                .iter_mut()
                .find(|s| s.id() == subscription.id())
                .ok_or_else(|| {
                    anyhow!("subscription {} is not saved", subscription.id().as_uuid())
                })?;
            *saved = Subscription::restore(
                *saved.id(),
                saved.subscriber().clone(),
                *saved.newsletter_id(),
                subscription.status(),
                *saved.subscribed_at(),
                *saved.confirmation_requested_at(),
                subscription.ended_at().copied(),
            );
            self.events.lock().unwrap().push(event.clone());
            self.status_updates.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn find_subscription(
            &self,
            id: &SubscriptionId,
        ) -> Result<Option<Subscription>, anyhow::Error> {
            Ok(self.saved().into_iter().find(|s| s.id() == id))
        }

        async fn find_latest_subscription_by_email(
            &self,
            newsletter_id: &NewsletterId,
            email: &EmailAddress,
        ) -> Result<Option<Subscription>, anyhow::Error> {
            Ok(self
                .saved()
                .into_iter()
                .filter(|s| s.subscriber().email() == email && s.newsletter_id() == newsletter_id)
                .max_by_key(|s| (*s.subscribed_at(), *s.id())))
        }

        /// The single lock stands for the Postgres row locks: the stored status is re-read under
        /// it, and only a Pending or Confirmed Subscription is written.
        async fn end_subscription(
            &self,
            subscription: &Subscription,
            event: &AuditEvent,
        ) -> Result<EndOutcome, anyhow::Error> {
            let mut subscriptions = self.subscriptions.lock().unwrap();
            let saved = subscriptions
                .iter_mut()
                .find(|s| s.id() == subscription.id())
                .ok_or_else(|| {
                    anyhow!("subscription {} is not saved", subscription.id().as_uuid())
                })?;
            if let Some(status) = self.concurrent_ending.lock().unwrap().take() {
                saved.end(status, Utc::now()).unwrap();
            }
            if saved.status().is_ended() {
                let ended_at = *saved.ended_at().unwrap();
                return Ok(EndOutcome::AlreadyEnded(saved.status(), ended_at));
            }
            *saved = Subscription::restore(
                *saved.id(),
                saved.subscriber().clone(),
                *saved.newsletter_id(),
                subscription.status(),
                *saved.subscribed_at(),
                *saved.confirmation_requested_at(),
                subscription.ended_at().copied(),
            );
            self.events.lock().unwrap().push(event.clone());
            Ok(EndOutcome::Ended)
        }
    }

    /// In-memory adapter for [UnsubscribeTokensPort]: a token is genuine when its MAC is
    /// `signed`, so a test can forge one with any other MAC.
    #[derive(Debug, Clone, Default)]
    struct FakeUnsubscribeTokens;

    impl UnsubscribeTokensPort for FakeUnsubscribeTokens {
        fn issue(&self, subscription_id: &SubscriptionId) -> UnsubscribeToken {
            UnsubscribeToken::from_parts(*subscription_id, "signed").unwrap()
        }

        fn verify(&self, token: &UnsubscribeToken) -> bool {
            token.mac() == "signed"
        }
    }

    /// The outbox messages the datastore recorded, oldest first. Shared with the datastore that
    /// records them, so a test reads what a write left behind.
    #[derive(Debug, Clone, Default)]
    struct Outbox {
        messages: Arc<Mutex<Vec<OutboxMessage<NewsletterOutbox>>>>,
    }

    impl Outbox {
        fn record(&self, message: &OutboxMessage<NewsletterOutbox>) {
            self.messages.lock().unwrap().push(message.clone());
        }

        /// The Subscription and token of every Confirmation Request recorded, oldest first.
        fn recorded(&self) -> Vec<(SubscriptionId, ConfirmationToken)> {
            self.messages
                .lock()
                .unwrap()
                .iter()
                .map(|message| match message.payload() {
                    NewsletterOutbox::ConfirmationRequest {
                        subscription_id,
                        token,
                    } => (*subscription_id, token.clone()),
                    NewsletterOutbox::IssueEmail { .. } => unreachable!("subscribing sends none"),
                })
                .collect()
        }

        fn last_token(&self) -> ConfirmationToken {
            self.recorded().pop().unwrap().1
        }
    }

    type TestService = SubscriptionService<InMemorySubscriptionDatastore, FakeUnsubscribeTokens>;

    const UNSUBSCRIBE_URL: &str = "https://example.com/unsubscribe";

    /// The service under test, its datastore, and the outbox the datastore records in, with a
    /// 24-hour window and at most 3 Confirmation Requests an hour.
    fn setup() -> (TestService, InMemorySubscriptionDatastore, Outbox) {
        let datastore = InMemorySubscriptionDatastore::default();
        let outbox = datastore.outbox.clone();
        let service = SubscriptionService::new(
            datastore.clone(),
            FakeUnsubscribeTokens,
            UNSUBSCRIBE_URL.to_string(),
            ConfirmationWindow::from_hours(24).unwrap(),
            ConfirmationRequestLimit::new(3, 60).unwrap(),
        );
        (service, datastore, outbox)
    }

    /// The service with one Published Newsletter, "Weekly Rust", whose id is returned too.
    fn setup_with_newsletter() -> (
        TestService,
        InMemorySubscriptionDatastore,
        Outbox,
        NewsletterId,
    ) {
        let (service, datastore, outbox) = setup();
        let newsletter = datastore.add_newsletter("Weekly Rust", NewsletterStatus::Published);
        (service, datastore, outbox, newsletter)
    }

    fn request(newsletter: NewsletterId, name: &str, email: &str) -> SubscribeRequest {
        SubscribeRequest::new(
            newsletter,
            SubscriberName::new(name).unwrap(),
            EmailAddress::new(email).unwrap(),
        )
    }

    async fn subscribe_ursula(service: &TestService, newsletter: NewsletterId) -> Subscription {
        assert_ok!(
            service
                .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
                .await
        )
    }

    async fn confirm(
        service: &TestService,
        token: &ConfirmationToken,
    ) -> Result<Subscription, ConfirmError> {
        service.confirm(&ConfirmRequest::new(token.clone())).await
    }

    #[tokio::test]
    async fn subscribing_creates_a_pending_subscription() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();

        let subscription = subscribe_ursula(&service, newsletter).await;

        assert_eq!(subscription.status(), SubscriptionStatus::Pending);
        assert_eq!(*subscription.newsletter_id(), newsletter);
        assert_eq!(subscription.subscriber().name().as_ref(), "le guin");
        assert_eq!(
            subscription.subscriber().email().as_ref(),
            "ursula@example.com"
        );
        assert_eq!(datastore.saved(), vec![subscription]);
    }

    #[tokio::test]
    async fn subscribe_records_one_confirmation_request_with_the_token() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();

        let subscription = subscribe_ursula(&service, newsletter).await;

        let recorded = outbox.recorded();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, *subscription.id());
        assert_eq!(
            datastore.saved_tokens(),
            HashMap::from([(recorded[0].1.clone(), *subscription.id())])
        );
        let messages = outbox.messages.lock().unwrap();
        assert_eq!(
            messages[0].payload().subject_id(),
            subscription.id().as_uuid()
        );
    }

    #[tokio::test]
    async fn each_confirmation_request_is_about_its_own_subscription() {
        let (service, datastore, outbox, rust) = setup_with_newsletter();
        let haskell = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);

        let to_rust = subscribe_ursula(&service, rust).await;
        let to_haskell = subscribe_ursula(&service, haskell).await;

        let about: Vec<_> = outbox.recorded().into_iter().map(|(id, _)| id).collect();
        assert_eq!(about, vec![*to_rust.id(), *to_haskell.id()]);
    }

    #[tokio::test]
    async fn a_refused_subscribe_records_nothing() {
        // Duplicate: the Subscriber already has a Confirmed Subscription.
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        assert_ok!(confirm(&service, &outbox.last_token()).await);
        datastore.backdate(24 * 365);
        let before = outbox.recorded().len();
        let duplicate = service
            .subscribe(&request(newsletter, "Ursula", "ursula@example.com"))
            .await;
        assert_matches!(duplicate, Err(SubscribeError::Duplicate { .. }));
        assert_eq!(outbox.recorded().len(), before);

        // The Confirmation Request Limit.
        let (service, _, outbox, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }
        let limited = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;
        assert_matches!(
            limited,
            Err(SubscribeError::TooManyConfirmationRequests { .. })
        );
        assert_eq!(outbox.recorded().len(), 3);

        // Changed concurrently, twice in a row.
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        datastore.fail_writes_as_changed_concurrently();
        let raced = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;
        assert_matches!(raced, Err(SubscribeError::ChangedConcurrently { .. }));
        assert!(outbox.recorded().is_empty());
        assert!(datastore.saved().is_empty());
    }

    #[tokio::test]
    async fn subscribing_to_a_draft_or_deleted_newsletter_is_unavailable() {
        let (service, datastore, outbox) = setup();
        let draft = datastore.add_newsletter("Draft", NewsletterStatus::Draft);
        let deleted = datastore.add_newsletter("Deleted", NewsletterStatus::Deleted);
        let unknown = NewsletterId::new();

        for newsletter in [draft, deleted, unknown] {
            let refused = service
                .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
                .await;

            assert_matches!(refused, Err(SubscribeError::NewsletterUnavailable));
        }
        assert!(datastore.saved().is_empty());
        assert!(outbox.recorded().is_empty());
    }

    /// Subscribing again, while Pending, to a Newsletter that has since been Deleted is refused
    /// before anything is stored or sent. The service's own read of the Newsletter sees it
    /// Deleted here; the datastore's re-check under its lock, for a Delete that lands between that
    /// read and the write, is pinned by the Postgres integration tests.
    #[tokio::test]
    async fn a_resend_for_a_deleted_newsletter_is_unavailable_and_sends_nothing() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Deleted);

        let refused = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;

        assert_matches!(refused, Err(SubscribeError::NewsletterUnavailable));
        assert_eq!(datastore.saved_tokens().len(), 1);
        assert_eq!(outbox.recorded().len(), 1);
    }

    #[tokio::test]
    async fn two_newsletters_can_be_subscribed_with_one_email() {
        let (service, datastore, _, rust) = setup_with_newsletter();
        let haskell = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);

        let to_rust = subscribe_ursula(&service, rust).await;
        let to_haskell = subscribe_ursula(&service, haskell).await;

        assert_ne!(to_rust.id(), to_haskell.id());
        assert_eq!(to_rust.subscriber().id(), to_haskell.subscriber().id());
        assert_eq!(*to_rust.newsletter_id(), rust);
        assert_eq!(*to_haskell.newsletter_id(), haskell);
        assert_eq!(datastore.saved(), vec![to_rust, to_haskell]);
    }

    /// The breakage in the brief: with one "latest Subscription" across Newsletters, subscribing
    /// to A while B was Pending resent B's Confirmation Request instead of subscribing to A.
    #[tokio::test]
    async fn subscribing_to_a_while_b_is_pending_starts_a_new_one_for_a() {
        let (service, datastore, outbox, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        let to_b = subscribe_ursula(&service, b).await;

        let to_a = subscribe_ursula(&service, a).await;

        assert_ne!(to_a.id(), to_b.id());
        assert_eq!(*to_a.newsletter_id(), a);
        assert_eq!(datastore.saved().len(), 2);
        let tokens = datastore.saved_tokens();
        assert_eq!(tokens[&outbox.last_token()], *to_a.id());
    }

    #[tokio::test]
    async fn a_confirmed_a_does_not_make_b_a_duplicate() {
        let (service, datastore, outbox, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        subscribe_ursula(&service, a).await;
        assert_ok!(confirm(&service, &outbox.last_token()).await);

        let to_b = subscribe_ursula(&service, b).await;

        assert_eq!(to_b.status(), SubscriptionStatus::Pending);
        assert_eq!(*to_b.newsletter_id(), b);
        // A is still a Duplicate.
        let again = service
            .subscribe(&request(a, "le guin", "ursula@example.com"))
            .await;
        assert_matches!(again, Err(SubscribeError::Duplicate { .. }));
    }

    #[tokio::test]
    async fn subscribing_again_never_renames() {
        let (service, datastore, _, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        subscribe_ursula(&service, a).await;

        // A resend to A, a new Subscription to B, and a new one to A after expiry.
        let resent = assert_ok!(
            service
                .subscribe(&request(a, "Ursula K. Le Guin", "ursula@example.com"))
                .await
        );
        let to_b = assert_ok!(
            service
                .subscribe(&request(b, "Ursula", "ursula@example.com"))
                .await
        );
        datastore.backdate(24);
        let renewed = assert_ok!(
            service
                .subscribe(&request(a, "U. K. Le Guin", "ursula@example.com"))
                .await
        );

        for returned in [resent, to_b, renewed] {
            assert_eq!(returned.subscriber().name().as_ref(), "le guin");
        }
        assert!(
            datastore
                .saved()
                .iter()
                .all(|s| s.subscriber().name().as_ref() == "le guin")
        );
    }

    #[tokio::test]
    async fn the_confirmation_request_limit_counts_across_newsletters() {
        let (service, datastore, outbox, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        let c = datastore.add_newsletter("Go Weekly", NewsletterStatus::Published);
        subscribe_ursula(&service, a).await;
        subscribe_ursula(&service, b).await;
        subscribe_ursula(&service, a).await;

        let refused = service
            .subscribe(&request(c, "le guin", "ursula@example.com"))
            .await;

        assert_matches!(
            refused,
            Err(SubscribeError::TooManyConfirmationRequests { .. })
        );
        assert_eq!(outbox.recorded().len(), 3);
        assert_eq!(datastore.saved().len(), 2);
    }

    #[tokio::test]
    async fn subscribing_while_pending_sends_another_confirmation_request_for_it() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let first = subscribe_ursula(&service, newsletter).await;
        let first_token = outbox.last_token();
        datastore.backdate(23);

        let resent = subscribe_ursula(&service, newsletter).await;

        assert_eq!(resent.id(), first.id());
        assert_eq!(resent.status(), SubscriptionStatus::Pending);
        assert_eq!(resent.subscriber().id(), first.subscriber().id());
        assert_eq!(datastore.saved(), vec![resent.clone()]);
        let second_token = outbox.last_token();
        assert_ne!(second_token, first_token);
        assert_eq!(outbox.recorded().len(), 2);
        assert_eq!(
            datastore.saved_tokens(),
            HashMap::from([(first_token, *first.id()), (second_token, *first.id())])
        );
    }

    #[tokio::test]
    async fn a_resent_confirmation_request_restarts_the_window_for_every_token() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let first_token = outbox.last_token();
        datastore.backdate(23);
        subscribe_ursula(&service, newsletter).await;
        // 46 hours after Subscribed At, but 23 after the latest Confirmation Request.
        datastore.backdate(23);

        let confirmed = assert_ok!(confirm(&service, &first_token).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn subscribing_while_confirmed_is_a_duplicate_subscription_and_keeps_the_name() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        assert_ok!(confirm(&service, &outbox.last_token()).await);
        datastore.backdate(24 * 365);

        let second = service
            .subscribe(&request(newsletter, "Ursula", "ursula@example.com"))
            .await;

        assert_matches!(second, Err(SubscribeError::Duplicate { .. }));
        let saved = datastore.saved();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].subscriber().name().as_ref(), "le guin");
        assert_eq!(outbox.recorded().len(), 1);
    }

    #[tokio::test]
    async fn subscribing_again_after_expiry_creates_a_new_subscription_for_the_same_subscriber() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let first = subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);

        let second = subscribe_ursula(&service, newsletter).await;

        assert_eq!(second.status(), SubscriptionStatus::Pending);
        assert_ne!(second.id(), first.id());
        assert_eq!(second.subscriber().id(), first.subscriber().id());
        assert_eq!(datastore.saved().len(), 2);
        assert_eq!(outbox.recorded().len(), 2);
        assert_eq!(datastore.saved_tokens().len(), 2);
    }

    #[tokio::test]
    async fn confirming_makes_the_pending_subscription_confirmed() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;

        let confirmed = assert_ok!(confirm(&service, &outbox.last_token()).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
        assert_eq!(datastore.saved(), vec![confirmed]);
    }

    #[tokio::test]
    async fn confirming_for_a_deleted_newsletter_is_refused_and_stays_pending() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let token = outbox.last_token();
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Deleted);

        let refused = confirm(&service, &token).await;

        assert_matches!(refused, Err(ConfirmError::NewsletterDeleted));
        assert_eq!(datastore.saved()[0].status(), SubscriptionStatus::Pending);
        assert_eq!(datastore.status_updates(), 0);

        // Restored, the same link works again within the Confirmation Window.
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Published);
        let confirmed = assert_ok!(confirm(&service, &token).await);
        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn confirming_twice_changes_nothing() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let token = outbox.last_token();
        let first = assert_ok!(confirm(&service, &token).await);

        let second = assert_ok!(confirm(&service, &token).await);

        assert_eq!(second, first);
        assert_eq!(datastore.saved(), vec![first]);
        assert_eq!(datastore.status_updates(), 1);
    }

    #[tokio::test]
    async fn confirming_with_an_unknown_token_is_refused() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;

        let result = confirm(&service, &ConfirmationToken::generate()).await;

        assert_matches!(result, Err(ConfirmError::UnknownToken));
        assert_eq!(datastore.status_updates(), 0);
    }

    #[tokio::test]
    async fn confirming_within_the_confirmation_window_succeeds() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.backdate(23);

        let confirmed = assert_ok!(confirm(&service, &outbox.last_token()).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn confirming_an_expired_subscription_is_refused() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);

        let result = confirm(&service, &outbox.last_token()).await;

        assert_matches!(result, Err(ConfirmError::Expired(_)));
        assert_eq!(datastore.saved()[0].status(), SubscriptionStatus::Pending);
        assert_eq!(datastore.status_updates(), 0);
    }

    #[tokio::test]
    async fn subscribing_records_subscription_requested_by_the_subscriber() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();

        let subscription = subscribe_ursula(&service, newsletter).await;

        let events = datastore.events();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].actor(),
            &Actor::Subscriber(*subscription.subscriber().id())
        );
        assert_eq!(events[0].action(), AuditAction::SubscriptionRequested);
        assert_eq!(
            events[0].resource(),
            &Resource::subscription(subscription.id())
        );
        assert!(events[0].details().is_empty());
    }

    #[tokio::test]
    async fn a_resend_records_subscription_requested_with_resend_true() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;

        let again = subscribe_ursula(&service, newsletter).await;

        assert_eq!(again.id(), subscription.id());
        let events = datastore.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].action(), AuditAction::SubscriptionRequested);
        assert_eq!(
            events[1].actor(),
            &Actor::Subscriber(*subscription.subscriber().id())
        );
        assert_eq!(
            events[1].resource(),
            &Resource::subscription(subscription.id())
        );
        assert_eq!(
            events[1].details().get("resend").map(String::as_str),
            Some("true")
        );
    }

    #[tokio::test]
    async fn confirming_records_subscription_confirmed_by_the_subscriber() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;

        assert_ok!(confirm(&service, &outbox.last_token()).await);

        let events = datastore.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].action(), AuditAction::SubscriptionConfirmed);
        assert_eq!(
            events[1].actor(),
            &Actor::Subscriber(*subscription.subscriber().id())
        );
        assert_eq!(
            events[1].resource(),
            &Resource::subscription(subscription.id())
        );

        // Confirming again changes nothing, so it records nothing.
        assert_ok!(confirm(&service, &outbox.last_token()).await);
        assert_eq!(datastore.events().len(), 2);
    }

    /// Two Subscribes for a returning Subscriber that both read one Confirmation Request sent:
    /// only the first insert may succeed.
    #[tokio::test]
    async fn an_insert_whose_expected_request_count_is_stale_is_refused() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let expired = subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);
        let subscriber = expired.subscriber().clone();
        let first = Subscription::pending(subscriber.clone(), newsletter);
        let second = Subscription::pending(subscriber, newsletter);

        assert_ok!(
            datastore
                .insert_subscription(
                    &first,
                    &ConfirmationToken::generate(),
                    Some(expired.id()),
                    1,
                    &event(&first, AuditAction::SubscriptionRequested),
                    &message_for(&first, &ConfirmationToken::generate()),
                )
                .await
        );
        let stale = datastore
            .insert_subscription(
                &second,
                &ConfirmationToken::generate(),
                Some(expired.id()),
                1,
                &event(&second, AuditAction::SubscriptionRequested),
                &message_for(&second, &ConfirmationToken::generate()),
            )
            .await;

        assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
        let ids: Vec<_> = datastore.saved().iter().map(|s| *s.id()).collect();
        assert_eq!(ids, vec![*expired.id(), *first.id()]);
        assert_eq!(datastore.saved_tokens().len(), 2);
    }

    /// A Subscribe that read the Expired Subscription as the latest, then read the Confirmation
    /// Request count after a concurrent Subscribe had already started a new Subscription: the
    /// count matches, but the latest Subscription it saw is gone, so its insert must be refused.
    #[tokio::test]
    async fn an_insert_whose_expected_latest_subscription_is_stale_is_refused() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let expired = subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);
        let subscriber = expired.subscriber().clone();
        let winner = Subscription::pending(subscriber.clone(), newsletter);
        let loser = Subscription::pending(subscriber, newsletter);
        assert_ok!(
            datastore
                .insert_subscription(
                    &winner,
                    &ConfirmationToken::generate(),
                    Some(expired.id()),
                    1,
                    &event(&winner, AuditAction::SubscriptionRequested),
                    &message_for(&winner, &ConfirmationToken::generate()),
                )
                .await
        );

        // The loser saw `expired` as the latest, but two Confirmation Requests sent.
        let stale = datastore
            .insert_subscription(
                &loser,
                &ConfirmationToken::generate(),
                Some(expired.id()),
                2,
                &event(&loser, AuditAction::SubscriptionRequested),
                &message_for(&loser, &ConfirmationToken::generate()),
            )
            .await;

        assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
        let ids: Vec<_> = datastore.saved().iter().map(|s| *s.id()).collect();
        assert_eq!(ids, vec![*expired.id(), *winner.id()]);
    }

    /// A resend that read the Subscription as Pending, but lost the race to a Confirm.
    #[tokio::test]
    async fn a_resend_for_a_subscription_that_is_no_longer_pending_is_refused() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let mut pending = subscribe_ursula(&service, newsletter).await;
        assert_ok!(confirm(&service, &outbox.last_token()).await);
        pending.request_confirmation_again();

        let stale = datastore
            .renew_confirmation_request(
                &pending,
                &ConfirmationToken::generate(),
                1,
                &event(&pending, AuditAction::SubscriptionRequested),
                &message_for(&pending, &ConfirmationToken::generate()),
            )
            .await;

        assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
        assert_eq!(datastore.saved_tokens().len(), 1);
    }

    #[tokio::test]
    async fn subscribing_past_the_confirmation_request_limit_is_refused_until_the_period_passes() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }

        // A different name does not get around the limit: it is per Subscriber.
        let refused = service
            .subscribe(&request(
                newsletter,
                "Ursula K. Le Guin",
                "ursula@example.com",
            ))
            .await;

        assert_matches!(
            refused,
            Err(SubscribeError::TooManyConfirmationRequests { .. })
        );
        assert_eq!(outbox.recorded().len(), 3);
        assert_eq!(datastore.saved_tokens().len(), 3);

        datastore.backdate(1);
        assert_ok!(
            service
                .subscribe(&request(
                    newsletter,
                    "Ursula K. Le Guin",
                    "ursula@example.com"
                ))
                .await
        );
        assert_eq!(outbox.recorded().len(), 4);
    }

    #[tokio::test]
    async fn the_limit_says_when_the_oldest_counted_request_leaves_the_period() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }
        let first_sent = *datastore.saved()[0].subscribed_at();

        let refused = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;

        let Err(SubscribeError::TooManyConfirmationRequests { retry_at, .. }) = refused else {
            panic!("expected the limit, got {refused:?}");
        };
        assert_eq!(retry_at, first_sent + TimeDelta::hours(1));
    }

    #[tokio::test]
    async fn the_limit_is_per_subscriber() {
        let (service, _, _, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }

        assert_ok!(
            service
                .subscribe(&request(newsletter, "Octavia", "octavia@example.com"))
                .await
        );
    }

    #[tokio::test]
    async fn a_confirmed_subscriber_is_a_duplicate_even_at_the_limit() {
        let (service, _, outbox, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }
        assert_ok!(confirm(&service, &outbox.last_token()).await);

        let second = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;

        assert_matches!(second, Err(SubscribeError::Duplicate { .. }));
    }

    fn admin() -> AuthenticatedAccount {
        AuthenticatedAccount {
            account: Account::restore(
                AccountId::new(),
                EmailAddress::new("admin@example.com").unwrap(),
                Role::Admin,
                AccountStatus::Active,
            ),
            session_id: SessionId::new(),
            publisher: None,
        }
    }

    fn email(raw: &str) -> EmailAddress {
        EmailAddress::new(raw).unwrap()
    }

    /// The genuine Unsubscribe Token of `subscription`.
    fn unsubscribe_token(subscription: &Subscription) -> UnsubscribeToken {
        FakeUnsubscribeTokens.issue(subscription.id())
    }

    /// Ursula's Subscription to `newsletter`, Confirmed.
    async fn confirmed_ursula(
        service: &TestService,
        outbox: &Outbox,
        newsletter: NewsletterId,
    ) -> Subscription {
        subscribe_ursula(service, newsletter).await;
        assert_ok!(confirm(service, &outbox.last_token()).await)
    }

    async fn remove(
        service: &TestService,
        newsletter: NewsletterId,
        subscription: &Subscription,
        reason: Option<&str>,
    ) -> Result<
        crate::domain::newsletter::ports::dto::admin_subscription::AdminSubscription,
        RemoveError,
    > {
        service
            .remove(
                &admin(),
                &newsletter,
                subscription.id(),
                reason.map(|r| RemovalReason::new(r).unwrap()),
            )
            .await
    }

    #[tokio::test]
    async fn unsubscribing_a_confirmed_subscription_ends_it_with_an_event() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.newsletter_id, newsletter);
        assert_eq!(unsubscribed.newsletter_name.to_string(), "Weekly Rust");
        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
        let saved = &datastore.saved()[0];
        assert_eq!(saved.status(), SubscriptionStatus::Unsubscribed);
        assert!(saved.ended_at().is_some());
        let events = datastore.events();
        let last = events.last().unwrap();
        assert_eq!(last.action(), AuditAction::SubscriptionUnsubscribed);
        assert_eq!(last.action().as_str(), "subscription.unsubscribed");
        assert_eq!(
            last.actor(),
            &Actor::Subscriber(*subscription.subscriber().id())
        );
        assert_eq!(last.resource(), &Resource::subscription(subscription.id()));
    }

    #[tokio::test]
    async fn an_expired_subscription_can_be_unsubscribed() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;
        datastore.backdate(25);

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
        assert_eq!(
            datastore.saved()[0].status(),
            SubscriptionStatus::Unsubscribed
        );
    }

    #[tokio::test]
    async fn unsubscribing_twice_records_one_event() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let token = unsubscribe_token(&subscription);
        assert_ok!(service.unsubscribe(&token).await);
        let ended = datastore.saved()[0].clone();
        let events = datastore.events().len();

        let again = assert_ok!(service.unsubscribe(&token).await);

        assert_eq!(again.status, SubscriptionStatus::Unsubscribed);
        assert_eq!(datastore.saved(), vec![ended]);
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn unsubscribing_a_removed_subscription_reports_removed() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        assert_ok!(remove(&service, newsletter, &subscription, None).await);
        let events = datastore.events().len();

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.status, SubscriptionStatus::Removed);
        assert_eq!(datastore.saved()[0].status(), SubscriptionStatus::Removed);
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn a_bad_token_is_unknown() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;
        let forged = UnsubscribeToken::from_parts(*subscription.id(), "forged").unwrap();
        let of_no_subscription = FakeUnsubscribeTokens.issue(&SubscriptionId::new());

        for token in [forged, of_no_subscription] {
            let refused = service.unsubscribe(&token).await;

            assert_matches!(refused, Err(UnsubscribeError::UnknownToken));
        }
        assert_eq!(datastore.saved()[0].status(), SubscriptionStatus::Pending);
        assert_eq!(datastore.events().len(), 1);
    }

    #[tokio::test]
    async fn unsubscribing_is_allowed_from_a_draft_newsletter() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Draft);

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
    }

    #[tokio::test]
    async fn removal_is_allowed_from_a_draft_newsletter() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Draft);

        let removed = assert_ok!(remove(&service, newsletter, &subscription, None).await);

        assert_eq!(removed.status, AdminSubscriptionStatus::Removed);
    }

    #[tokio::test]
    async fn unsubscribing_is_allowed_from_a_deleted_newsletter() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Deleted);

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
    }

    #[tokio::test]
    async fn confirming_an_unsubscribed_subscription_is_ended() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;
        assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        let refused = confirm(&service, &outbox.last_token()).await;

        assert_matches!(refused, Err(ConfirmError::Ended));
        assert_eq!(
            datastore.saved()[0].status(),
            SubscriptionStatus::Unsubscribed
        );
        assert_eq!(datastore.status_updates(), 0);
    }

    #[tokio::test]
    async fn subscribing_again_after_unsubscribe_starts_a_new_pending_subscription() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let first = confirmed_ursula(&service, &outbox, newsletter).await;
        assert_ok!(service.unsubscribe(&unsubscribe_token(&first)).await);

        let second = subscribe_ursula(&service, newsletter).await;

        assert_ne!(second.id(), first.id());
        assert_eq!(second.status(), SubscriptionStatus::Pending);
        assert_eq!(second.subscriber().id(), first.subscriber().id());
        let statuses: Vec<_> = datastore.saved().iter().map(|s| s.status()).collect();
        assert_eq!(
            statuses,
            vec![
                SubscriptionStatus::Unsubscribed,
                SubscriptionStatus::Pending
            ]
        );
    }

    #[tokio::test]
    async fn lookup_finds_the_latest_subscription_to_that_newsletter() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let other = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        let first = confirmed_ursula(&service, &outbox, newsletter).await;
        assert_ok!(service.unsubscribe(&unsubscribe_token(&first)).await);
        datastore.backdate(1);
        let latest = subscribe_ursula(&service, newsletter).await;
        subscribe_ursula(&service, other).await;

        let found = assert_ok!(
            service
                .lookup(&admin(), &newsletter, &email("ursula@example.com"))
                .await
        );

        assert_eq!(found.subscription_id, *latest.id());
        assert_eq!(found.status, AdminSubscriptionStatus::Pending);
        assert_eq!(found.subscribed_at, *latest.subscribed_at());
        assert_eq!(found.ended_at, None);
    }

    #[tokio::test]
    async fn lookup_reports_ended_subscriptions_with_when_they_ended() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        let found = assert_ok!(
            service
                .lookup(&admin(), &newsletter, &email("ursula@example.com"))
                .await
        );

        assert_eq!(found.status, AdminSubscriptionStatus::Unsubscribed);
        assert_eq!(found.ended_at, datastore.saved()[0].ended_at().copied());
        assert!(found.ended_at.is_some());
    }

    #[tokio::test]
    async fn lookup_reports_expired() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);

        let found = assert_ok!(
            service
                .lookup(&admin(), &newsletter, &email("ursula@example.com"))
                .await
        );

        assert_eq!(found.status, AdminSubscriptionStatus::Expired);
        assert_eq!(found.status.as_str(), "expired");
    }

    #[tokio::test]
    async fn lookup_of_an_unknown_email_and_of_no_subscription_are_both_not_found() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        let other = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        subscribe_ursula(&service, other).await;

        for address in ["octavia@example.com", "ursula@example.com"] {
            let refused = service.lookup(&admin(), &newsletter, &email(address)).await;

            assert_matches!(refused, Err(LookupError::NotFound));
        }
    }

    #[tokio::test]
    async fn lookup_on_an_unknown_or_purged_newsletter_is_not_found() {
        let (service, datastore, _, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.purge_newsletter(&newsletter);

        for id in [newsletter, NewsletterId::new()] {
            let refused = service
                .lookup(&admin(), &id, &email("ursula@example.com"))
                .await;

            assert_matches!(refused, Err(LookupError::NotFound));
        }
    }

    #[tokio::test]
    async fn removal_ends_it_with_the_admin_as_actor_and_the_reason_in_details() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let caller = admin();

        let removed = assert_ok!(
            service
                .remove(
                    &caller,
                    &newsletter,
                    subscription.id(),
                    Some(RemovalReason::new("  asked by phone ").unwrap()),
                )
                .await
        );

        assert_eq!(removed.subscription_id, *subscription.id());
        assert_eq!(removed.status, AdminSubscriptionStatus::Removed);
        let saved = &datastore.saved()[0];
        assert_eq!(saved.status(), SubscriptionStatus::Removed);
        assert_eq!(removed.ended_at, saved.ended_at().copied());
        assert!(removed.ended_at.is_some());
        let events = datastore.events();
        let last = events.last().unwrap();
        assert_eq!(last.action(), AuditAction::SubscriptionRemoved);
        assert_eq!(last.actor(), &caller.actor());
        assert_eq!(last.resource(), &Resource::subscription(subscription.id()));
        assert_eq!(
            last.details().get("reason").map(String::as_str),
            Some("asked by phone")
        );
    }

    #[tokio::test]
    async fn removal_without_a_reason_records_no_details() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;

        assert_ok!(remove(&service, newsletter, &subscription, None).await);

        assert!(datastore.events().last().unwrap().details().is_empty());
    }

    #[tokio::test]
    async fn removing_another_newsletters_subscription_is_not_found() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let other = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let unknown = Subscription::pending(subscription.subscriber().clone(), newsletter);

        for (id, of) in [(other, &subscription), (newsletter, &unknown)] {
            let refused = remove(&service, id, of, None).await;

            assert_matches!(refused, Err(RemoveError::NotFound));
        }
        assert_eq!(datastore.saved()[0].status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn removing_from_an_unknown_or_purged_newsletter_is_not_found() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        datastore.purge_newsletter(&newsletter);
        let events = datastore.events().len();

        for id in [newsletter, NewsletterId::new()] {
            let refused = remove(&service, id, &subscription, None).await;

            assert_matches!(refused, Err(RemoveError::NotFound));
        }
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn removal_is_allowed_from_a_deleted_newsletter() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Deleted);

        let removed = assert_ok!(remove(&service, newsletter, &subscription, None).await);

        assert_eq!(removed.status, AdminSubscriptionStatus::Removed);
    }

    #[tokio::test]
    async fn removing_twice_records_one_event() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let first = assert_ok!(remove(&service, newsletter, &subscription, Some("spam")).await);
        let events = datastore.events().len();

        let second = assert_ok!(remove(&service, newsletter, &subscription, Some("again")).await);

        assert_eq!(second, first);
        assert_eq!(datastore.events().len(), events);
    }

    /// A Removal that read the Subscription as Confirmed, but lost the race to an Unsubscribe:
    /// the datastore's re-read under its lock answers with the stored ending, and the Removal
    /// reports it without writing or retrying.
    #[tokio::test]
    async fn a_removal_that_loses_the_race_reports_the_winners_ending_and_records_nothing() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let events = datastore.events().len();
        datastore.end_concurrently_before_next_write(SubscriptionStatus::Unsubscribed);

        let removed = assert_ok!(remove(&service, newsletter, &subscription, None).await);

        assert_eq!(removed.status, AdminSubscriptionStatus::Unsubscribed);
        assert_eq!(removed.ended_at, datastore.saved()[0].ended_at().copied());
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn an_unsubscribe_that_loses_the_race_to_a_purge_reports_closed() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;
        let events = datastore.events().len();
        datastore.end_concurrently_before_next_write(SubscriptionStatus::Closed);

        let unsubscribed = assert_ok!(service.unsubscribe(&unsubscribe_token(&subscription)).await);

        assert_eq!(unsubscribed.status, SubscriptionStatus::Closed);
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn an_ending_written_over_an_ended_subscription_is_already_ended() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let mut stale = confirmed_ursula(&service, &outbox, newsletter).await;
        assert_ok!(service.unsubscribe(&unsubscribe_token(&stale)).await);
        let stored = datastore.saved()[0].clone();
        let events = datastore.events().len();
        stale.end(SubscriptionStatus::Removed, Utc::now()).unwrap();

        let outcome = assert_ok!(
            datastore
                .end_subscription(&stale, &event(&stale, AuditAction::SubscriptionRemoved))
                .await
        );

        assert_eq!(
            outcome,
            EndOutcome::AlreadyEnded(
                SubscriptionStatus::Unsubscribed,
                *stored.ended_at().unwrap()
            )
        );
        assert_eq!(datastore.saved(), vec![stored]);
        assert_eq!(datastore.events().len(), events);
    }

    #[tokio::test]
    async fn the_unsubscribe_link_carries_a_token_that_unsubscribes() {
        let (service, datastore, outbox, newsletter) = setup_with_newsletter();
        let subscription = confirmed_ursula(&service, &outbox, newsletter).await;

        let link = service.unsubscribe_link(&subscription);

        let raw = link
            .strip_prefix(&format!("{UNSUBSCRIBE_URL}?token="))
            .unwrap();
        let token = UnsubscribeToken::parse(raw).unwrap();
        let unsubscribed = assert_ok!(service.unsubscribe(&token).await);
        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
        assert_eq!(
            datastore.saved()[0].status(),
            SubscriptionStatus::Unsubscribed
        );
    }

    /// The one place the real signing adapter meets `unsubscribe_link`: the other link tests use
    /// a fake. The adapter is only reached from this test module, never from the service.
    #[tokio::test]
    async fn the_unsubscribe_link_verifies_with_the_real_hmac_tokens() {
        use crate::outbound::tokens::hmac_unsubscribe_tokens::HmacUnsubscribeTokens;
        let tokens = HmacUnsubscribeTokens::new(secrecy::SecretString::from(
            "a-test-unsubscribe-key-of-32-bytes!".to_string(),
        ));
        let datastore = InMemorySubscriptionDatastore::default();
        let newsletter = datastore.add_newsletter("Weekly Rust", NewsletterStatus::Published);
        let service = SubscriptionService::new(
            datastore,
            tokens.clone(),
            UNSUBSCRIBE_URL.to_string(),
            ConfirmationWindow::from_hours(24).unwrap(),
            ConfirmationRequestLimit::new(3, 60).unwrap(),
        );
        let subscription = assert_ok!(
            service
                .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
                .await
        );

        let link = service.unsubscribe_link(&subscription);

        let raw = link
            .strip_prefix(&format!("{UNSUBSCRIBE_URL}?token="))
            .unwrap();
        let token = UnsubscribeToken::parse(raw).unwrap();
        assert_eq!(token.subscription_id(), *subscription.id());
        assert!(tokens.verify(&token));
        let unsubscribed = assert_ok!(service.unsubscribe(&token).await);
        assert_eq!(unsubscribed.status, SubscriptionStatus::Unsubscribed);
    }

    #[tokio::test]
    async fn the_unsubscribe_link_appends_the_token_to_a_url_with_a_query() {
        let (_, datastore, _, newsletter) = setup_with_newsletter();
        let service = SubscriptionService::new(
            datastore.clone(),
            FakeUnsubscribeTokens,
            "https://example.com/unsubscribe?lang=en".to_string(),
            ConfirmationWindow::from_hours(24).unwrap(),
            ConfirmationRequestLimit::new(3, 60).unwrap(),
        );
        let subscription = subscribe_ursula(&service, newsletter).await;
        let t = unsubscribe_token(&subscription);

        assert_eq!(
            service.unsubscribe_link(&subscription),
            format!(
                "https://example.com/unsubscribe?lang=en&token={}",
                t.as_str()
            )
        );
        assert_eq!(
            setup().0.unsubscribe_link(&subscription),
            format!("{UNSUBSCRIBE_URL}?token={}", t.as_str())
        );
    }
}
