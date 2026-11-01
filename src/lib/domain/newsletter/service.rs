/*!
Module `service` provides the canonical implementation of the [SubscriptionServicePort] port. All
subscription-domain logic is defined here.
*/

use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use anyhow::Context;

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
}

impl<D, E> SubscriptionService<D, E>
where
    D: SubscriptionDatastorePort,
    E: EmailSenderPort,
{
    pub fn new(datastore: D, email_sender: E) -> Self {
        Self {
            datastore,
            email_sender,
        }
    }
}

impl<D, E> SubscriptionServicePort for SubscriptionService<D, E>
where
    D: SubscriptionDatastorePort,
    E: EmailSenderPort,
{
    /// A new Subscriber gets a Pending [Subscription] and a [ConfirmationToken], which are
    /// persisted before the confirmation request is sent and the Subscription is returned.
    ///
    /// # Errors
    ///
    /// - Propagates any [SubscribeError] returned by the [SubscriptionDatastorePort].
    /// - [SubscribeError::Unknown] if the confirmation request cannot be sent. The Subscription
    ///   stays persisted in that case.
    async fn subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        let subscriber = Subscriber::new(req.name().clone(), req.email().clone());
        let subscription = Subscription::pending(subscriber);
        let token = ConfirmationToken::generate();

        self.datastore
            .insert_subscription(&subscription, &token)
            .await?;
        self.email_sender
            .send_confirmation_request(subscription.subscriber(), &token)
            .await
            .with_context(|| {
                format!(
                    "failed to send the confirmation request for subscription {}",
                    subscription.id().as_uuid()
                )
            })?;
        // todo: add metrics

        Ok(subscription)
    }

    /// The [Subscription] given the token becomes Confirmed, and its new status is persisted. An
    /// already Confirmed Subscription is returned as it is.
    ///
    /// # Errors
    ///
    /// - [ConfirmError::UnknownToken] if no Subscription was given the token.
    /// - Propagates any [ConfirmError] returned by the [SubscriptionDatastorePort].
    async fn confirm(&self, req: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
        let mut subscription = self
            .datastore
            .find_subscription_by_token(req.token())
            .await?
            .ok_or(ConfirmError::UnknownToken)?;

        if subscription.status() == SubscriptionStatus::Confirmed {
            return Ok(subscription);
        }

        subscription.confirm();
        self.datastore
            .update_subscription_status(&subscription)
            .await?;

        Ok(subscription)
    }
}

#[cfg(test)]
mod tests {
    use super::SubscriptionService;
    use crate::domain::newsletter::entities::id::SubscriptionId;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
    use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use anyhow::anyhow;
    use claims::{assert_matches, assert_ok};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// In-memory adapter for [SubscriptionDatastorePort]: Subscriptions keyed by Email Address,
    /// and the Subscription each Confirmation Token was given.
    #[derive(Debug, Clone, Default)]
    struct InMemorySubscriptionDatastore {
        subscriptions: Arc<Mutex<HashMap<String, Subscription>>>,
        tokens: Arc<Mutex<HashMap<ConfirmationToken, SubscriptionId>>>,
        status_updates: Arc<AtomicUsize>,
    }

    impl InMemorySubscriptionDatastore {
        fn saved(&self) -> Vec<Subscription> {
            self.subscriptions
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect()
        }

        fn saved_tokens(&self) -> HashMap<ConfirmationToken, SubscriptionId> {
            self.tokens.lock().unwrap().clone()
        }

        fn status_updates(&self) -> usize {
            self.status_updates.load(Ordering::SeqCst)
        }
    }

    impl SubscriptionDatastorePort for InMemorySubscriptionDatastore {
        async fn insert_subscription(
            &self,
            subscription: &Subscription,
            token: &ConfirmationToken,
        ) -> Result<(), SubscribeError> {
            let email = subscription.subscriber().email();
            let mut subscriptions = self.subscriptions.lock().unwrap();
            if subscriptions.contains_key(email.as_ref()) {
                return Err(SubscribeError::Duplicate {
                    email: email.clone(),
                });
            }
            subscriptions.insert(email.to_string(), subscription.clone());
            self.tokens
                .lock()
                .unwrap()
                .insert(token.clone(), *subscription.id());
            Ok(())
        }

        async fn find_subscription_by_token(
            &self,
            token: &ConfirmationToken,
        ) -> Result<Option<Subscription>, ConfirmError> {
            let Some(id) = self.tokens.lock().unwrap().get(token).copied() else {
                return Ok(None);
            };
            Ok(self
                .subscriptions
                .lock()
                .unwrap()
                .values()
                .find(|subscription| *subscription.id() == id)
                .cloned())
        }

        async fn update_subscription_status(
            &self,
            subscription: &Subscription,
        ) -> Result<(), ConfirmError> {
            let mut subscriptions = self.subscriptions.lock().unwrap();
            let saved = subscriptions
                .get_mut(subscription.subscriber().email().as_ref())
                .ok_or_else(|| {
                    anyhow!("subscription {} is not saved", subscription.id().as_uuid())
                })?;
            *saved = subscription.clone();
            self.status_updates.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    /// In-memory adapter for [EmailSenderPort] that records every confirmation request, or fails
    /// every send when built with [InMemoryEmailSender::failing].
    #[derive(Debug, Clone, Default)]
    struct InMemoryEmailSender {
        confirmation_requests: Arc<Mutex<Vec<(EmailAddress, ConfirmationToken)>>>,
        fails: bool,
    }

    impl InMemoryEmailSender {
        fn failing() -> Self {
            Self {
                fails: true,
                ..Self::default()
            }
        }

        fn sent_confirmation_requests(&self) -> Vec<(EmailAddress, ConfirmationToken)> {
            self.confirmation_requests.lock().unwrap().clone()
        }
    }

    impl EmailSenderPort for InMemoryEmailSender {
        async fn send_confirmation_request(
            &self,
            subscriber: &Subscriber,
            token: &ConfirmationToken,
        ) -> Result<(), anyhow::Error> {
            if self.fails {
                return Err(anyhow!("mail server unavailable"));
            }
            self.confirmation_requests
                .lock()
                .unwrap()
                .push((subscriber.email().clone(), token.clone()));
            Ok(())
        }
    }

    fn request(name: &str, email: &str) -> SubscribeRequest {
        SubscribeRequest::new(
            SubscriberName::new(name).unwrap(),
            EmailAddress::new(email).unwrap(),
        )
    }

    fn service(
        datastore: &InMemorySubscriptionDatastore,
        email_sender: &InMemoryEmailSender,
    ) -> SubscriptionService<InMemorySubscriptionDatastore, InMemoryEmailSender> {
        SubscriptionService::new(datastore.clone(), email_sender.clone())
    }

    /// Subscribes Ursula and returns the Confirmation Token her confirmation request carried.
    async fn subscribe_ursula(
        service: &SubscriptionService<InMemorySubscriptionDatastore, InMemoryEmailSender>,
        email_sender: &InMemoryEmailSender,
    ) -> ConfirmationToken {
        assert_ok!(
            service
                .subscribe(&request("le guin", "ursula@example.com"))
                .await
        );
        let (_, token) = email_sender.sent_confirmation_requests().pop().unwrap();
        token
    }

    #[tokio::test]
    async fn subscribing_creates_a_pending_subscription() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);

        let subscription = assert_ok!(
            service
                .subscribe(&request("le guin", "ursula@example.com"))
                .await
        );

        assert_eq!(subscription.status(), SubscriptionStatus::Pending);
        assert_eq!(subscription.subscriber().name().as_ref(), "le guin");
        assert_eq!(
            subscription.subscriber().email().as_ref(),
            "ursula@example.com"
        );
        assert_eq!(datastore.saved(), vec![subscription]);
    }

    #[tokio::test]
    async fn subscribing_sends_a_confirmation_request_with_the_saved_token() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);

        let subscription = assert_ok!(
            service
                .subscribe(&request("le guin", "ursula@example.com"))
                .await
        );

        let sent = email_sender.sent_confirmation_requests();
        assert_eq!(sent.len(), 1);
        let (email, token) = &sent[0];
        assert_eq!(email.as_ref(), "ursula@example.com");
        assert_eq!(
            datastore.saved_tokens(),
            HashMap::from([(token.clone(), *subscription.id())])
        );
    }

    #[tokio::test]
    async fn subscribing_twice_with_one_email_address_is_a_duplicate_subscription() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);

        assert_ok!(
            service
                .subscribe(&request("le guin", "ursula@example.com"))
                .await
        );
        let second = service
            .subscribe(&request("Ursula", "ursula@example.com"))
            .await;

        assert_matches!(second, Err(SubscribeError::Duplicate { .. }));
        assert_eq!(datastore.saved().len(), 1);
        assert_eq!(email_sender.sent_confirmation_requests().len(), 1);
    }

    #[tokio::test]
    async fn subscribing_fails_when_the_confirmation_request_cannot_be_sent() {
        let datastore = InMemorySubscriptionDatastore::default();
        let service = service(&datastore, &InMemoryEmailSender::failing());

        let result = service
            .subscribe(&request("le guin", "ursula@example.com"))
            .await;

        assert_matches!(result, Err(SubscribeError::Unknown(_)));
    }

    #[tokio::test]
    async fn confirming_makes_the_pending_subscription_confirmed() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);
        let token = subscribe_ursula(&service, &email_sender).await;

        let confirmed = assert_ok!(service.confirm(&ConfirmRequest::new(token)).await);

        assert_eq!(confirmed.status(), SubscriptionStatus::Confirmed);
        assert_eq!(datastore.saved(), vec![confirmed]);
    }

    #[tokio::test]
    async fn confirming_twice_changes_nothing() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);
        let token = subscribe_ursula(&service, &email_sender).await;
        let first = assert_ok!(service.confirm(&ConfirmRequest::new(token.clone())).await);

        let second = assert_ok!(service.confirm(&ConfirmRequest::new(token)).await);

        assert_eq!(second, first);
        assert_eq!(datastore.saved(), vec![first]);
        assert_eq!(datastore.status_updates(), 1);
    }

    #[tokio::test]
    async fn confirming_with_an_unknown_token_is_refused() {
        let datastore = InMemorySubscriptionDatastore::default();
        let email_sender = InMemoryEmailSender::default();
        let service = service(&datastore, &email_sender);
        subscribe_ursula(&service, &email_sender).await;

        let result = service
            .confirm(&ConfirmRequest::new(ConfirmationToken::generate()))
            .await;

        assert_matches!(result, Err(ConfirmError::UnknownToken));
        assert_eq!(datastore.status_updates(), 0);
    }
}
