use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A request to Subscribe: to which Newsletter, who is asking, and where it should go.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubscribeRequest {
    newsletter_id: NewsletterId,
    name: SubscriberName,
    email: EmailAddress,
}

impl SubscribeRequest {
    pub fn new(newsletter_id: NewsletterId, name: SubscriberName, email: EmailAddress) -> Self {
        Self {
            newsletter_id,
            name,
            email,
        }
    }

    pub fn newsletter_id(&self) -> &NewsletterId {
        &self.newsletter_id
    }

    pub fn name(&self) -> &SubscriberName {
        &self.name
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }
}

#[derive(Debug, Error)]
pub enum SubscribeError {
    /// The Newsletter is not Published: it is a Draft, Deleted, or does not exist. The three look
    /// the same, so the public cannot tell a Draft from a Newsletter that never existed.
    #[error("newsletter not found")]
    NewsletterUnavailable,

    /// A Duplicate Subscription: the Subscriber with this Email Address already has a Confirmed
    /// Subscription to this Newsletter.
    #[error("{email} is already subscribed")]
    Duplicate { email: EmailAddress },

    /// The Subscriber has been sent as many Confirmation Requests as the Confirmation Request
    /// Limit allows. Nothing was persisted or sent.
    #[error("too many confirmation requests for {email}, please try again after {retry_at}")]
    TooManyConfirmationRequests {
        email: EmailAddress,
        /// When another Confirmation Request may be sent.
        retry_at: DateTime<Utc>,
    },

    /// Another Subscribe for the same Email Address changed its Subscriber or Subscriptions
    /// between this one's read and its write. Nothing was persisted; subscribing again re-reads.
    #[error("{email} changed while subscribing, please try again")]
    ChangedConcurrently { email: EmailAddress },

    #[error(transparent)]
    Unknown(#[from] anyhow::Error), // to be extended as new error scenarios are introduced
}
