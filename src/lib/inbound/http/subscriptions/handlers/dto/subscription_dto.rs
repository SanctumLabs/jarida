use crate::domain::newsletter::entities::subscription::Subscription;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// `SubscriptionResponseDto` represents the response data for a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubscriptionResponseDto {
    id: String,
    newsletter_id: String,
    subscriber_id: String,
    name: String,
    email: String,
    status: String,
    subscribed_at: DateTime<Utc>,
}

impl From<&Subscription> for SubscriptionResponseDto {
    fn from(subscription: &Subscription) -> Self {
        let subscriber = subscription.subscriber();
        Self {
            id: subscription.id().as_uuid().to_string(),
            newsletter_id: subscription.newsletter_id().as_uuid().to_string(),
            subscriber_id: subscriber.id().as_uuid().to_string(),
            name: subscriber.name().to_string(),
            email: subscriber.email().to_string(),
            status: subscription.status().to_string(),
            subscribed_at: *subscription.subscribed_at(),
        }
    }
}
