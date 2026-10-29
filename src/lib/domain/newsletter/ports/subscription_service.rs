use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::create_subscription_request::{
    CreateSubscriptionError, CreateSubscriptionRequest,
};

/// Subscription service for handling newsletter subscriptions.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionServicePort: Send + Clone + Sync + 'static {
    /// Asynchronously create a new [Subscription].
    ///
    /// # Errors
    ///
    /// - [CreateSubscriptionError::Duplicate] if a [Subscription] with the same [EmailAddress] already exists.
    fn create_subscription(
        &self,
        req: &CreateSubscriptionRequest,
    ) -> impl Future<Output = Result<Subscription, CreateSubscriptionError>> + Send;
}
