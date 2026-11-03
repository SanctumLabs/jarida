use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
use chrono::{DateTime, Utc};
use std::fmt::{Display, Formatter};
use thiserror::Error;

/// A request to Subscribe: who is asking, and where the Newsletter should go.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubscribeRequest {
    name: SubscriberName,
    email: EmailAddress,
}

impl SubscribeRequest {
    pub fn new(name: SubscriberName, email: EmailAddress) -> Self {
        Self { name, email }
    }

    pub fn name(&self) -> &SubscriberName {
        &self.name
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }
}

impl Display for SubscribeRequest {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "(name={}, email={})", self.name, self.email)
    }
}

#[derive(Debug, Error)]
pub enum SubscribeError {
    /// A Duplicate Subscription: the Subscriber with this Email Address already has a Confirmed
    /// Subscription.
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
