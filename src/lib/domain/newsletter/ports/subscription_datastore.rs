use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;

/// `SubscriptionDatastorePort` represents a store of Subscriptions and their Subscribers.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously persist a new [Subscription] together with its Subscriber.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::Duplicate] if a Subscriber with the same Email Address
    ///   already exists. Nothing is persisted in that case.
    fn insert_subscription(
        &self,
        subscription: &Subscription,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;
}
