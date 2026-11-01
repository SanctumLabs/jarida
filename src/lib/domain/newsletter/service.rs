/*!
Module `service` provides the canonical implementation of the [SubscriptionServicePort] port. All
subscription-domain logic is defined here.
*/

use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;

/// Canonical implementation of the [SubscriptionServicePort] port, through which the newsletter
/// domain is consumed.
#[derive(Debug, Clone)]
pub struct SubscriptionService<D>
where
    D: SubscriptionDatastorePort,
{
    datastore: D,
}

impl<D> SubscriptionService<D>
where
    D: SubscriptionDatastorePort,
{
    pub fn new(datastore: D) -> Self {
        Self { datastore }
    }
}

impl<D> SubscriptionServicePort for SubscriptionService<D>
where
    D: SubscriptionDatastorePort,
{
    /// A new Subscriber gets a Pending [Subscription], which is persisted before it is returned.
    ///
    /// # Errors
    ///
    /// - Propagates any [SubscribeError] returned by the [SubscriptionDatastorePort].
    async fn subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
        let subscriber = Subscriber::new(req.name().clone(), req.email().clone());
        let subscription = Subscription::pending(subscriber);

        self.datastore.insert_subscription(&subscription).await?;
        // todo: send the confirmation request, add metrics

        Ok(subscription)
    }
}

#[cfg(test)]
mod tests {
    use super::SubscriptionService;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use claims::{assert_matches, assert_ok};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// In-memory adapter for [SubscriptionDatastorePort], keyed by Email Address.
    #[derive(Debug, Clone, Default)]
    struct InMemorySubscriptionDatastore {
        subscriptions: Arc<Mutex<HashMap<String, Subscription>>>,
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
    }

    impl SubscriptionDatastorePort for InMemorySubscriptionDatastore {
        async fn insert_subscription(
            &self,
            subscription: &Subscription,
        ) -> Result<(), SubscribeError> {
            let email = subscription.subscriber().email();
            let mut subscriptions = self.subscriptions.lock().unwrap();
            if subscriptions.contains_key(email.as_ref()) {
                return Err(SubscribeError::Duplicate {
                    email: email.clone(),
                });
            }
            subscriptions.insert(email.to_string(), subscription.clone());
            Ok(())
        }
    }

    fn request(name: &str, email: &str) -> SubscribeRequest {
        SubscribeRequest::new(
            SubscriberName::new(name).unwrap(),
            EmailAddress::new(email).unwrap(),
        )
    }

    #[tokio::test]
    async fn subscribing_creates_a_pending_subscription() {
        let datastore = InMemorySubscriptionDatastore::default();
        let service = SubscriptionService::new(datastore.clone());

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
    async fn subscribing_twice_with_one_email_address_is_a_duplicate_subscription() {
        let datastore = InMemorySubscriptionDatastore::default();
        let service = SubscriptionService::new(datastore.clone());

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
    }
}
