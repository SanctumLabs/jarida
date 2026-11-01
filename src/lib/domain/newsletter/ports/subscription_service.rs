use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};

/// The Newsletter's subscription operations, as consumed by inbound adapters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionServicePort: Send + Sync + Clone + 'static {
    /// Subscribe, sending a Confirmation Request for a Pending [Subscription] and returning it. A
    /// new Email Address makes a new Subscriber; a known one reuses its Subscriber, whose
    /// Subscriber Name becomes the one in the request. A Subscriber whose latest Subscription is
    /// Pending and not Expired gets that Subscription back with a new Confirmation Token and a
    /// restarted Confirmation Window; otherwise a new Pending Subscription is created.
    ///
    /// # Errors
    ///
    /// - [SubscribeError::Duplicate] if the Subscriber with the Email Address already has a
    ///   Confirmed Subscription.
    /// - [SubscribeError::TooManyConfirmationRequests] if the Subscriber has been sent as many
    ///   Confirmation Requests as the Confirmation Request Limit allows.
    fn subscribe(
        &self,
        req: &SubscribeRequest,
    ) -> impl Future<Output = Result<Subscription, SubscribeError>> + Send;

    /// Confirm the [Subscription] that was given the request's Confirmation Token, making it
    /// Confirmed. Confirming a Subscription that is already Confirmed changes nothing.
    ///
    /// # Errors
    ///
    /// - [ConfirmError::UnknownToken] if no Subscription was given the Confirmation Token.
    /// - [ConfirmError::Expired] if the Subscription is Expired.
    fn confirm(
        &self,
        req: &ConfirmRequest,
    ) -> impl Future<Output = Result<Subscription, ConfirmError>> + Send;
}
