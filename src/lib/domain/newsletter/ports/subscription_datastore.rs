use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

/// `SubscriptionDatastorePort` represents a store of Subscriptions and their Subscribers.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously persist a new [Subscription] together with its Subscriber and the
    /// [ConfirmationToken] that Confirms it, all or nothing.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::Duplicate] if a Subscriber with the same Email Address
    ///   already exists. Nothing is persisted in that case.
    fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;

    /// Asynchronously find the [Subscription] that was given `token`, if any.
    fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<Option<Subscription>, ConfirmError>> + Send;

    /// Asynchronously store the current Subscription Status of an existing [Subscription].
    fn update_subscription_status(
        &self,
        subscription: &Subscription,
    ) -> impl Future<Output = Result<(), ConfirmError>> + Send;
}
