use crate::domain::newsletter::entities::subscription::Subscription;
use serde::Serialize;

/// The public answer to a Subscribe: the Newsletter and the Subscription Status, nothing more.
///
/// Anyone can Subscribe with any email address, and the first Subscriber Name wins, so the
/// response must not reveal what is stored: not the Subscriber Name, nor the Subscriber's or the
/// Subscription's id, nor when it was made. It carries only what the caller already sent or can
/// infer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubscribeResponseDto {
    newsletter_id: String,
    status: String,
}

impl From<&Subscription> for SubscribeResponseDto {
    fn from(subscription: &Subscription) -> Self {
        Self {
            newsletter_id: subscription.newsletter_id().as_uuid().to_string(),
            status: subscription.status().to_string(),
        }
    }
}
