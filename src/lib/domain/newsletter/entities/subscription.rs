use crate::domain::newsletter::entities::subscription_name::SubscriptionName;
use crate::domain::newsletter::values::email::EmailAddress;
use sqlx::types::chrono::{DateTime, Utc};
use std::fmt::{Display, Formatter};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Subscription {
    id: uuid::Uuid,
    name: SubscriptionName,
    email: EmailAddress,
    subscribed_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

impl Display for Subscription {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} | {} | {}", self.id, self.name(), self.email())
    }
}

impl Subscription {
    pub fn new(name: SubscriptionName, email_address: EmailAddress) -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            name,
            email: email_address,
            subscribed_at: Utc::now(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        }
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
