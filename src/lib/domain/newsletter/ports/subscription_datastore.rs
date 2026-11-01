use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::email::EmailAddress;

/// `SubscriptionDatastorePort` represents a store of Subscriptions and their Subscribers.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously find the Subscriber with `email`, if any.
    fn find_subscriber(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Option<Subscriber>, SubscribeError>> + Send;

    /// Asynchronously find `subscriber`'s most recent [Subscription] by Subscribed At, if any.
    fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
    ) -> impl Future<Output = Result<Option<Subscription>, SubscribeError>> + Send;

    /// Asynchronously persist a new [Subscription] and the [ConfirmationToken] that Confirms it,
    /// all or nothing. Its Subscriber is stored too: inserted when new, or given the
    /// Subscription's Subscriber Name when they already exist.
    ///
    /// `expected_latest` is the Subscriber's latest Subscription as the caller last saw it (`None`
    /// for a new Subscriber, or one with no Subscriptions). The caller decided from it that a new
    /// Subscription is allowed, so the check and the insert MUST be atomic: concurrent calls for
    /// one Subscriber are serialised, and the latest Subscription is re-read before anything is
    /// written.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::Duplicate] if a different Subscriber with the same Email
    ///   Address already exists, or if the Subscriber's latest Subscription is no longer
    ///   `expected_latest`. Nothing is persisted in either case.
    fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_latest: Option<SubscriptionId>,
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
