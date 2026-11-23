use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::ports::dto::admin_subscription::{
    AdminSubscription, LookupError, RemoveError,
};
use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
use crate::domain::newsletter::ports::dto::subscribe_request::{SubscribeError, SubscribeRequest};
use crate::domain::newsletter::ports::dto::unsubscribe::{UnsubscribeError, Unsubscribed};
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::removal_reason::RemovalReason;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;

/// The Newsletter's subscription operations, as consumed by inbound adapters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait SubscriptionServicePort: Send + Sync + Clone + 'static {
    /// Subscribe to the request's Newsletter, sending a Confirmation Request for a Pending
    /// [Subscription] and returning it. A new Email Address makes a new Subscriber; a known one
    /// reuses its Subscriber, whose Subscriber Name stays the one they first gave. A Subscriber
    /// whose latest Subscription to the Newsletter is Pending and not Expired gets that
    /// Subscription back with a new Confirmation Token and a restarted Confirmation Window;
    /// otherwise a new Pending Subscription is created.
    ///
    /// # Errors
    ///
    /// - [SubscribeError::NewsletterUnavailable] if the Newsletter is a Draft, Deleted, or does
    ///   not exist.
    /// - [SubscribeError::Duplicate] if the Subscriber with the Email Address already has a
    ///   Confirmed Subscription to the Newsletter.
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
    /// - [ConfirmError::NewsletterDeleted] if the Subscription's Newsletter is Deleted. The
    ///   Subscription stays as it is.
    /// - [ConfirmError::Expired] if the Subscription is Expired.
    /// - [ConfirmError::Ended] if the Subscription has Ended.
    fn confirm(
        &self,
        req: &ConfirmRequest,
    ) -> impl Future<Output = Result<Subscription, ConfirmError>> + Send;

    /// Unsubscribe the Subscription the Unsubscribe Token was issued for, whatever its
    /// Newsletter's status. A Pending (Expired included) or Confirmed Subscription becomes
    /// Unsubscribed; one that has already Ended stays as it is, and its ending is returned.
    ///
    /// # Errors
    ///
    /// - [UnsubscribeError::UnknownToken] if the token's signature is wrong or the Subscription
    ///   it names does not exist.
    fn unsubscribe(
        &self,
        token: &UnsubscribeToken,
    ) -> impl Future<Output = Result<Unsubscribed, UnsubscribeError>> + Send;

    /// Admin Lookup: the latest Subscription to the Newsletter of the Subscriber with `email`,
    /// whatever its status. Reads only.
    ///
    /// # Errors
    ///
    /// - [LookupError::Forbidden] if the caller may not manage Newsletters. Checked first.
    /// - [LookupError::NotFound] if the Newsletter does not exist or was purged, the Email
    ///   Address is unknown, or its Subscriber has no Subscription to the Newsletter.
    fn lookup(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<AdminSubscription, LookupError>> + Send;

    /// Removal: the caller ends the Subscription, whatever its Newsletter's status, with
    /// `reason` recorded in the Audit Event only. A Subscription that has already Ended stays as
    /// it is, and is returned with its ending.
    ///
    /// # Errors
    ///
    /// - [RemoveError::Forbidden] if the caller may not manage Newsletters. Checked first.
    /// - [RemoveError::NotFound] if the Newsletter does not exist or was purged, or the
    ///   Subscription does not exist or is to another Newsletter.
    fn remove(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        subscription_id: &SubscriptionId,
        reason: Option<RemovalReason>,
    ) -> impl Future<Output = Result<AdminSubscription, RemoveError>> + Send;

    /// The link that lets the Subscriber Unsubscribe `subscription`:
    /// `<unsubscribe_url>?token=<Unsubscribe Token>`, or `&token=` when the URL already has a
    /// query. The same Subscription always gets the same link.
    fn unsubscribe_link(&self, subscription: &Subscription) -> String;
}
