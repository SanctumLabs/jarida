/*!
Module `service` provides the canonical implementation of the [SubscriptionServicePort] port. All
subscription-domain logic is defined here.
*/

use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::create_subscription_request::{
    CreateSubscriptionError, CreateSubscriptionRequest,
};
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;

/// Canonical implementation of the [BlogService] port, through which the blog domain API is
/// consumed.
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
    /// Create the [Subscription] specified in `req` and trigger notifications.
    ///
    /// # Errors
    ///
    /// - Propagates any [CreateSubscriptionError] returned by the [SubscriptionDatastorePort].
    async fn create_subscription(
        &self,
        req: &CreateSubscriptionRequest,
    ) -> Result<Subscription, CreateSubscriptionError> {
        let result = self.datastore.create_subscription(req).await;
        // todo: add metrics and notifications
        // if result.is_err() {
        //     self.metrics.record_author_creation_failure().await;
        // } else {
        //     self.metrics.record_author_creation_success().await;
        //     self.author_notifier
        //         .author_created(result.as_ref().unwrap())
        //         .await;
        // }

        result
    }
}
