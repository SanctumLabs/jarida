use crate::domain::newsletter::entities::subscription::Subscription;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// `CreateSubscriptionResponseDto` represents the response data for creating a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreateSubscriptionResponseDto {
    id: String,
    name: String,
    email: String,
    subscribed_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

impl From<&Subscription> for CreateSubscriptionResponseDto {
    fn from(subscription: &Subscription) -> Self {
        Self {
            id: subscription.id().as_uuid().to_string(),
            name: subscription.name().to_string(),
            email: subscription.email().to_string(),
            subscribed_at: subscription.subscribed_at().to_utc(),
            created_at: subscription.created_at().to_utc(),
            updated_at: subscription.updated_at().to_utc(),
            deleted_at: subscription.deleted_at().map(|d| d.to_utc()),
        }
    }
}
