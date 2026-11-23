use crate::domain::newsletter::entities::subscription::SubscriptionExpired;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use thiserror::Error;

/// A request to Confirm: the Confirmation Token the Subscriber received at their Email Address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConfirmRequest {
    token: ConfirmationToken,
}

impl ConfirmRequest {
    pub fn new(token: ConfirmationToken) -> Self {
        Self { token }
    }

    pub fn token(&self) -> &ConfirmationToken {
        &self.token
    }
}

#[derive(Debug, Error)]
pub enum ConfirmError {
    /// No Subscription was ever given this Confirmation Token.
    #[error("no subscription has this confirmation token")]
    UnknownToken,

    /// The Subscription's Newsletter is Deleted. The Subscription stays Pending; if the Newsletter
    /// is Restored, the same token Confirms it while its Confirmation Window is open.
    #[error("this newsletter is no longer available")]
    NewsletterDeleted,

    /// The Subscription was given this Confirmation Token, but it is Expired.
    #[error(transparent)]
    Expired(#[from] SubscriptionExpired),

    /// The Subscription has Ended (Unsubscribed, Removed or Closed). It cannot be Confirmed.
    #[error("this subscription has ended")]
    Ended,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error), // to be extended as new error scenarios are introduced
}
