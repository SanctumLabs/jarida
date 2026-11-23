use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use thiserror::Error;

/// What an Unsubscribe answers: which Newsletter the Subscription was to, and how it has Ended.
/// Nothing about the Subscriber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsubscribed {
    pub newsletter_id: NewsletterId,
    pub newsletter_name: NewsletterName,
    /// [SubscriptionStatus::Unsubscribed] when this Unsubscribe ended it, or the ending it
    /// already had.
    pub status: SubscriptionStatus,
}

#[derive(Debug, Error)]
pub enum UnsubscribeError {
    /// The Unsubscribe Token was not issued for any Subscription: its signature is wrong, or the
    /// Subscription it names does not exist.
    #[error("no subscription has this unsubscribe token")]
    UnknownToken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}
