use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::create_subscription_request::{
    CreateSubscriptionError, CreateSubscriptionRequest,
};

/// `SubscriptionDatastore` represents a store of subscription data.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously persist a new [Subscription].
    ///
    /// # Errors
    ///
    /// - MUST return [CreateSubscriptionError::Duplicate] if a [Subscription] with the same [EmailAddress]
    ///   already exists.
    fn create_subscription(
        &self,
        req: &CreateSubscriptionRequest,
    ) -> impl Future<Output = Result<Subscription, CreateSubscriptionError>> + Send;
}
