use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::entities::subscription_name::SubscriptionName;
use crate::domain::newsletter::values::email::EmailAddress;
use sqlx::types::chrono::{DateTime, Utc};
use std::fmt::{Display, Formatter};
use thiserror::Error;
use uuid::Uuid;

/// Errors that can occur when constructing or mutating a [`Subscription`].
#[derive(Debug, Error)]
pub enum SubscriptionError {
    #[error("Invalid name: {0}")]
    Invalid(String),

    #[error("Invalid email: {0}")]
    InvalidEmail(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Subscription {
    id: SubscriptionId,
    name: SubscriptionName,
    email: EmailAddress,
    subscribed_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

impl Display for Subscription {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} | {} | {}",
            self.id().as_uuid(),
            self.name(),
            self.email()
        )
    }
}

impl Subscription {
    pub fn new(id: SubscriptionId, name: SubscriptionName, email: EmailAddress) -> Self {
        Self {
            id,
            name,
            email,
            subscribed_at: Utc::now(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        }
    }

    pub fn from(
        id: Uuid,
        name: String,
        email: String,
        subscribed_at: DateTime<Utc>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
        deleted_at: Option<DateTime<Utc>>,
    ) -> Result<Self, anyhow::Error> {
        let subscription_id = SubscriptionId::from_uuid(id);
        let subscription_name = SubscriptionName::new(&name)?;
        let subscription_email = EmailAddress::new(&email)?;

        Ok(Self {
            id: subscription_id,
            name: subscription_name,
            email: subscription_email,
            subscribed_at,
            created_at,
            updated_at,
            deleted_at,
        })
    }

    pub fn id(&self) -> &SubscriptionId {
        &self.id
    }

    pub fn name(&self) -> &SubscriptionName {
        &self.name
    }

    pub fn email(&self) -> &EmailAddress {
        &self.email
    }

    pub fn subscribed_at(&self) -> &DateTime<Utc> {
        &self.subscribed_at
    }

    pub fn created_at(&self) -> &DateTime<Utc> {
        &self.created_at
    }

    pub fn updated_at(&self) -> &DateTime<Utc> {
        &self.updated_at
    }

    pub fn deleted_at(&self) -> &Option<DateTime<Utc>> {
        &self.deleted_at
    }
}
