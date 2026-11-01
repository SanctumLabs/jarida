use crate::domain::newsletter::entities::subscription_name::SubscriptionName;
use crate::domain::newsletter::values::email::EmailAddress;

use derive_more::From;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, From)]
pub struct CreateSubscriptionRequest {
    name: SubscriptionName,
    email: EmailAddress,
}

impl CreateSubscriptionRequest {
    pub fn new(name: SubscriptionName, email: EmailAddress) -> Self {
        Self { name, email }
    }

    pub fn name(&self) -> &SubscriptionName {
        &self.name
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }
}

#[derive(Debug, Error)]
pub enum CreateSubscriptionError {
    #[error("subscription with email {email} already exists")]
    Duplicate { email: EmailAddress },

    #[error(transparent)]
    Unknown(#[from] anyhow::Error), // to be extended as new error scenarios are introduced
}
