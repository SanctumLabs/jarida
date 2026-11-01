use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::subscriber_name::SubscriberName;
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

#[derive(Debug, Error)]
pub enum SubscribeError {
    /// A Duplicate Subscription: the Subscriber with this Email Address already has a Confirmed
    /// Subscription.
    #[error("{email} is already subscribed")]
    Duplicate { email: EmailAddress },

    /// Another Subscribe for the same Email Address changed its Subscriber or Subscriptions
    /// between this one's read and its write. Nothing was persisted; subscribing again re-reads.
    #[error("{email} changed while subscribing, please try again")]
    ChangedConcurrently { email: EmailAddress },

    #[error(transparent)]
    Unknown(#[from] anyhow::Error), // to be extended as new error scenarios are introduced
}
