/*!
Module `service` provides the canonical implementation of the [SubscriptionServicePort] port. All
subscription-domain logic is defined here.
*/

use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::{
    ConfirmRefused, Subscription, SubscriptionExpired,
};
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use anyhow::{Context, anyhow};
use chrono::Utc;

/// Canonical implementation of the [SubscriptionServicePort] port, through which the newsletter
/// domain is consumed.
#[derive(Debug, Clone)]
pub struct SubscriptionService<D, E>
where
    D: SubscriptionDatastorePort,
    E: EmailSenderPort,
{
    datastore: D,
    email_sender: E,
    confirmation_window: ConfirmationWindow,
    confirmation_request_limit: ConfirmationRequestLimit,
}

impl<D, E> SubscriptionService<D, E>
where
    D: SubscriptionDatastorePort,
    E: EmailSenderPort,
{
    pub fn new(
        datastore: D,
        email_sender: E,
        confirmation_window: ConfirmationWindow,
        confirmation_request_limit: ConfirmationRequestLimit,
    ) -> Self {
        Self {
            datastore,
            email_sender,
            confirmation_window,
            confirmation_request_limit,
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

    /// One attempt at Subscribing: persist a Confirmation Request for the right Pending
    /// Subscription, then send it.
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
                self.datastore
                    .insert_subscription(&subscription, &token, None, 0, &event)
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
                        self.datastore
                            .renew_confirmation_request(&latest, &token, sent.len(), &event)
                            .await?;
                        latest
                    }
                    // No Current Subscription to this Newsletter: start a new one.
                    _ => {
                        let subscription = Subscription::pending(subscriber, newsletter.id);
                        let event = Self::event(&subscription, AuditAction::SubscriptionRequested);
                        self.datastore
                            .insert_subscription(
                                &subscription,
                                &token,
                                latest_id.as_ref(),
                                sent.len(),
                                &event,
                            )
                            .await?;
                        subscription
                    }
                }
            }
        };

        self.email_sender
            .send_confirmation_request(subscription.subscriber(), &newsletter.name, &token)
            .await
            .with_context(|| {
                format!(
                    "failed to send the confirmation request for subscription {}",
                    subscription.id().as_uuid()
                )
            })?;
        tracing::info!(
            subscription_id = %subscription.id().as_uuid(),
            "confirmation request sent"
        );
        // todo: add metrics

        Ok(subscription)
    }
}

impl<D, E> SubscriptionServicePort for SubscriptionService<D, E>
where
    D: SubscriptionDatastorePort,
    E: EmailSenderPort,
{
    /// A Confirmation Request and its [ConfirmationToken] are persisted before the request is
    /// sent and the Pending [Subscription] is returned.
    ///
    /// # Errors
    ///
    /// - [SubscribeError::NewsletterUnavailable] if the Newsletter is not Published.
    /// - [SubscribeError::Duplicate] if the Subscriber already has a Confirmed Subscription to the
    ///   Newsletter.
    /// - [SubscribeError::TooManyConfirmationRequests] if the Confirmation Request Limit is
    ///   reached. Nothing is persisted or sent.
    /// - [SubscribeError::ChangedConcurrently] if concurrent Subscribes for the Email Address
    ///   won the race twice in a row.
    /// - Propagates any other [SubscribeError] returned by the [SubscriptionDatastorePort].
    /// - [SubscribeError::Unknown] if the Confirmation Request cannot be sent. What was persisted
    ///   stays, so the Subscription is still Pending and Subscribing again resends.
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
}

#[cfg(test)]
mod tests {
    use super::SubscriptionService;
    use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
    use crate::domain::newsletter::ports::subscription_datastore::{
        NewsletterSummary, SubscriptionDatastorePort,
    };
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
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
    }

    impl InMemorySubscriptionDatastore {
        /// Stores a Newsletter called `name` in `status`, and returns its id.
        fn add_newsletter(&self, name: &str, status: NewsletterStatus) -> NewsletterId {
            let id = NewsletterId::new();
            self.newsletters.lock().unwrap().insert(
                id,
                NewsletterSummary {
                    id,
                    name: NewsletterName::new(name).unwrap(),
                    status,
                },
            );
            id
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
        ) -> Result<(), SubscribeError> {
            let subscriber = subscription.subscriber();
            let changed = || SubscribeError::ChangedConcurrently {
                email: subscriber.email().clone(),
            };
            if !self.newsletter_is(subscription.newsletter_id(), NewsletterStatus::Published) {
                return Err(SubscribeError::NewsletterUnavailable);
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
    }

    /// One Confirmation Request as sent: to whom, naming which Newsletter, with which token.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct SentRequest {
        email: EmailAddress,
        subscriber_name: SubscriberName,
        newsletter: NewsletterName,
        token: ConfirmationToken,
    }

    /// In-memory adapter for [EmailSenderPort] that records every Confirmation Request, or fails
    /// every send while [InMemoryEmailSender::set_failing] is on.
    #[derive(Debug, Clone, Default)]
    struct InMemoryEmailSender {
        confirmation_requests: Arc<Mutex<Vec<SentRequest>>>,
        fails: Arc<AtomicBool>,
    }

    impl InMemoryEmailSender {
        fn set_failing(&self, fails: bool) {
            self.fails.store(fails, Ordering::SeqCst);
        }

        fn sent_confirmation_requests(&self) -> Vec<SentRequest> {
            self.confirmation_requests.lock().unwrap().clone()
        }

        fn last_token(&self) -> ConfirmationToken {
            self.sent_confirmation_requests().pop().unwrap().token
        }
    }

    impl EmailSenderPort for InMemoryEmailSender {
        async fn send_confirmation_request(
            &self,
            subscriber: &Subscriber,
            newsletter: &NewsletterName,
            token: &ConfirmationToken,
        ) -> Result<(), anyhow::Error> {
            if self.fails.load(Ordering::SeqCst) {
                return Err(anyhow!("mail server unavailable"));
            }
            self.confirmation_requests
                .lock()
                .unwrap()
                .push(SentRequest {
                    email: subscriber.email().clone(),
                    subscriber_name: subscriber.name().clone(),
                    newsletter: newsletter.clone(),
                    token: token.clone(),
                });
            Ok(())
        }
    }

    type TestService = SubscriptionService<InMemorySubscriptionDatastore, InMemoryEmailSender>;

    /// The service under test, its datastore, and its email sender, with a 24-hour window and
    /// at most 3 Confirmation Requests an hour.
    fn setup() -> (
        TestService,
        InMemorySubscriptionDatastore,
        InMemoryEmailSender,
    ) {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = SubscriptionService::new(
            datastore.clone(),
            email_sender.clone(),
            ConfirmationWindow::from_hours(24).unwrap(),
            ConfirmationRequestLimit::new(3, 60).unwrap(),
        );
        (service, datastore, email_sender)
    }

    /// The service with one Published Newsletter, "Weekly Rust", whose id is returned too.
    fn setup_with_newsletter() -> (
        TestService,
        InMemorySubscriptionDatastore,
        InMemoryEmailSender,
        NewsletterId,
    ) {
        let (service, datastore, email_sender) = setup();
        let newsletter = datastore.add_newsletter("Weekly Rust", NewsletterStatus::Published);
        (service, datastore, email_sender, newsletter)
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
    async fn subscribing_sends_a_confirmation_request_with_the_saved_token() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();

        let subscription = subscribe_ursula(&service, newsletter).await;

        let sent = email_sender.sent_confirmation_requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email.as_ref(), "ursula@example.com");
        assert_eq!(
            datastore.saved_tokens(),
            HashMap::from([(sent[0].token.clone(), *subscription.id())])
        );
    }

    #[tokio::test]
    async fn the_confirmation_names_the_newsletter() {
        let (service, datastore, email_sender, rust) = setup_with_newsletter();
        let haskell = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);

        subscribe_ursula(&service, rust).await;
        subscribe_ursula(&service, haskell).await;

        let named: Vec<_> = email_sender
            .sent_confirmation_requests()
            .into_iter()
            .map(|sent| sent.newsletter.to_string())
            .collect();
        assert_eq!(named, vec!["Weekly Rust", "Haskell Digest"]);
    }

    #[tokio::test]
    async fn subscribing_to_a_draft_or_deleted_newsletter_is_unavailable() {
        let (service, datastore, email_sender) = setup();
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
        assert!(email_sender.sent_confirmation_requests().is_empty());
    }

    /// Subscribing again, while Pending, to a Newsletter that has since been Deleted is refused
    /// before anything is stored or sent. The service's own read of the Newsletter sees it
    /// Deleted here; the datastore's re-check under its lock, for a Delete that lands between that
    /// read and the write, is pinned by the Postgres integration tests.
    #[tokio::test]
    async fn a_resend_for_a_deleted_newsletter_is_unavailable_and_sends_nothing() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.set_newsletter_status(&newsletter, NewsletterStatus::Deleted);

        let refused = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;

        assert_matches!(refused, Err(SubscribeError::NewsletterUnavailable));
        assert_eq!(datastore.saved_tokens().len(), 1);
        assert_eq!(email_sender.sent_confirmation_requests().len(), 1);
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
        let (service, datastore, email_sender, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        let to_b = subscribe_ursula(&service, b).await;

        let to_a = subscribe_ursula(&service, a).await;

        assert_ne!(to_a.id(), to_b.id());
        assert_eq!(*to_a.newsletter_id(), a);
        assert_eq!(datastore.saved().len(), 2);
        let tokens = datastore.saved_tokens();
        assert_eq!(tokens[&email_sender.last_token()], *to_a.id());
    }

    #[tokio::test]
    async fn a_confirmed_a_does_not_make_b_a_duplicate() {
        let (service, datastore, email_sender, a) = setup_with_newsletter();
        let b = datastore.add_newsletter("Haskell Digest", NewsletterStatus::Published);
        subscribe_ursula(&service, a).await;
        assert_ok!(confirm(&service, &email_sender.last_token()).await);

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
        let (service, datastore, email_sender, a) = setup_with_newsletter();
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
        assert_eq!(email_sender.sent_confirmation_requests().len(), 3);
        assert_eq!(datastore.saved().len(), 2);
    }

    #[tokio::test]
    async fn subscribing_while_pending_sends_another_confirmation_request_for_it() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        let first = subscribe_ursula(&service, newsletter).await;
        let first_token = email_sender.last_token();
        datastore.backdate(23);

        let resent = subscribe_ursula(&service, newsletter).await;

        assert_eq!(resent.id(), first.id());
        assert_eq!(resent.status(), SubscriptionStatus::Pending);
        assert_eq!(resent.subscriber().id(), first.subscriber().id());
        assert_eq!(datastore.saved(), vec![resent.clone()]);
        let second_token = email_sender.last_token();
        assert_ne!(second_token, first_token);
        assert_eq!(email_sender.sent_confirmation_requests().len(), 2);
        assert_eq!(
            datastore.saved_tokens(),
            HashMap::from([(first_token, *first.id()), (second_token, *first.id())])
        );
    }

    #[tokio::test]
    async fn a_resent_confirmation_request_restarts_the_window_for_every_token() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let first_token = email_sender.last_token();
        datastore.backdate(23);
        subscribe_ursula(&service, newsletter).await;
        // 46 hours after Subscribed At, but 23 after the latest Confirmation Request.
        datastore.backdate(23);

        let confirmed = assert_ok!(confirm(&service, &first_token).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn subscribing_after_a_failed_send_sends_the_confirmation_request_again() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        email_sender.set_failing(true);
        let failed = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;
        assert_matches!(failed, Err(SubscribeError::Unknown(_)));
        email_sender.set_failing(false);

        let resent = subscribe_ursula(&service, newsletter).await;

        assert_eq!(datastore.saved(), vec![resent]);
        let token = email_sender.last_token();
        assert_ok!(confirm(&service, &token).await);
    }

    #[tokio::test]
    async fn subscribing_while_confirmed_is_a_duplicate_subscription_and_keeps_the_name() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        assert_ok!(confirm(&service, &email_sender.last_token()).await);
        datastore.backdate(24 * 365);

        let second = service
            .subscribe(&request(newsletter, "Ursula", "ursula@example.com"))
            .await;

        assert_matches!(second, Err(SubscribeError::Duplicate { .. }));
        let saved = datastore.saved();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].subscriber().name().as_ref(), "le guin");
        assert_eq!(email_sender.sent_confirmation_requests().len(), 1);
    }

    #[tokio::test]
    async fn subscribing_again_after_expiry_creates_a_new_subscription_for_the_same_subscriber() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        let first = subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);

        let second = subscribe_ursula(&service, newsletter).await;

        assert_eq!(second.status(), SubscriptionStatus::Pending);
        assert_ne!(second.id(), first.id());
        assert_eq!(second.subscriber().id(), first.subscriber().id());
        assert_eq!(datastore.saved().len(), 2);
        assert_eq!(email_sender.sent_confirmation_requests().len(), 2);
        assert_eq!(datastore.saved_tokens().len(), 2);
    }

    #[tokio::test]
    async fn confirming_makes_the_pending_subscription_confirmed() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;

        let confirmed = assert_ok!(confirm(&service, &email_sender.last_token()).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
        assert_eq!(datastore.saved(), vec![confirmed]);
    }

    #[tokio::test]
    async fn confirming_for_a_deleted_newsletter_is_refused_and_stays_pending() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let token = email_sender.last_token();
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
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        let token = email_sender.last_token();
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
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.backdate(23);

        let confirmed = assert_ok!(confirm(&service, &email_sender.last_token()).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
    }

    #[tokio::test]
    async fn confirming_an_expired_subscription_is_refused() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        subscribe_ursula(&service, newsletter).await;
        datastore.backdate(24);

        let result = confirm(&service, &email_sender.last_token()).await;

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
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        let subscription = subscribe_ursula(&service, newsletter).await;

        assert_ok!(confirm(&service, &email_sender.last_token()).await);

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
        assert_ok!(confirm(&service, &email_sender.last_token()).await);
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
                    &event(&first, AuditAction::SubscriptionRequested)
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
                    &event(&winner, AuditAction::SubscriptionRequested)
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
            )
            .await;

        assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
        let ids: Vec<_> = datastore.saved().iter().map(|s| *s.id()).collect();
        assert_eq!(ids, vec![*expired.id(), *winner.id()]);
    }

    /// A resend that read the Subscription as Pending, but lost the race to a Confirm.
    #[tokio::test]
    async fn a_resend_for_a_subscription_that_is_no_longer_pending_is_refused() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
        let mut pending = subscribe_ursula(&service, newsletter).await;
        assert_ok!(confirm(&service, &email_sender.last_token()).await);
        pending.request_confirmation_again();

        let stale = datastore
            .renew_confirmation_request(
                &pending,
                &ConfirmationToken::generate(),
                1,
                &event(&pending, AuditAction::SubscriptionRequested),
            )
            .await;

        assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
        assert_eq!(datastore.saved_tokens().len(), 1);
    }

    #[tokio::test]
    async fn subscribing_past_the_confirmation_request_limit_is_refused_until_the_period_passes() {
        let (service, datastore, email_sender, newsletter) = setup_with_newsletter();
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
        assert_eq!(email_sender.sent_confirmation_requests().len(), 3);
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
        assert_eq!(email_sender.sent_confirmation_requests().len(), 4);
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
        let (service, _, email_sender, newsletter) = setup_with_newsletter();
        for _ in 0..3 {
            subscribe_ursula(&service, newsletter).await;
        }
        assert_ok!(confirm(&service, &email_sender.last_token()).await);

        let second = service
            .subscribe(&request(newsletter, "le guin", "ursula@example.com"))
            .await;

        assert_matches!(second, Err(SubscribeError::Duplicate { .. }));
    }
}
