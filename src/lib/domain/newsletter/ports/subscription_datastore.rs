use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::email::EmailAddress;
use chrono::{DateTime, Utc};

/// `SubscriptionDatastorePort` represents a store of Subscriptions and their Subscribers.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Every Confirmation Request leaves exactly one [ConfirmationToken] behind, so the number of
/// Confirmation Requests ever sent to a Subscriber only grows. The writes below take that number
/// as the caller last read it (`expected_requests`): the caller decided from what it read that
/// the write is allowed, so the writes MUST check, atomically with writing, that it is unchanged.
/// They check the latest Subscription the caller read the same way, because the caller reads the
/// latest Subscription and the count in separate steps: a concurrent Subscribe can commit between
/// them, so the count alone can match a state the caller never saw.
/// Concurrent writes for one Subscriber are serialised.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously find the Subscriber with `email`, if any.
    fn find_subscriber(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Option<Subscriber>, SubscribeError>> + Send;

    /// Asynchronously find `subscriber`'s most recent [Subscription] by Subscribed At, if any. Its
    /// `confirmation_requested_at` is when its newest Confirmation Token was issued.
    fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
    ) -> impl Future<Output = Result<Option<Subscription>, SubscribeError>> + Send;

    /// Asynchronously find when every Confirmation Request ever sent to `subscriber` was sent,
    /// across all their Subscriptions, oldest first.
    fn find_confirmation_requests(
        &self,
        subscriber: &Subscriber,
    ) -> impl Future<Output = Result<Vec<DateTime<Utc>>, SubscribeError>> + Send;

    /// Asynchronously persist a new [Subscription] and the [ConfirmationToken] of its first
    /// Confirmation Request, all or nothing. Its Subscriber is stored too: inserted when new, or
    /// given the Subscription's Subscriber Name when they already exist.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::ChangedConcurrently] if a different Subscriber with the same
    ///   Email Address already exists, if the Subscriber's latest Subscription by Subscribed At is
    ///   not `expected_latest` (`None`: they have none), or if the Subscriber has been sent other
    ///   than `expected_requests` Confirmation Requests. Nothing is persisted in any of these cases.
    fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_latest: Option<&SubscriptionId>,
        expected_requests: usize,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;

    /// Asynchronously record another Confirmation Request for an existing Pending [Subscription]:
    /// store `token` as its newest Confirmation Token, issued at the Subscription's
    /// `confirmation_requested_at`, and store its Subscriber's current Subscriber Name. Earlier
    /// tokens keep identifying the Subscription.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::ChangedConcurrently] if `subscription` is no longer its
    ///   Subscriber's latest Subscription, is no longer Pending, or if the Subscriber has been
    ///   sent other than `expected_requests` Confirmation Requests. Nothing is persisted then.
    fn renew_confirmation_request(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_requests: usize,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;

    /// Asynchronously find the [Subscription] that was given `token`, if any. Its
    /// `confirmation_requested_at` is when its newest token was issued.
    fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<Option<Subscription>, ConfirmError>> + Send;

    /// Asynchronously store the current Subscription Status of an existing [Subscription].
    ///
    /// MUST be serialized with the Subscribe writes for the same Subscriber, so a Confirmation
    /// Request is never recorded for a Subscription after it became Confirmed.
    fn update_subscription_status(
        &self,
        subscription: &Subscription,
    ) -> impl Future<Output = Result<(), ConfirmError>> + Send;
}
