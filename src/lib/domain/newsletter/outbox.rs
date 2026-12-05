//! What the newsletter context asks the outbox to deliver.

use uuid::Uuid;

use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::outbox::values::outbox_payload::OutboxPayload;

/// A message the newsletter context owes. The subject of each is the row it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewsletterOutbox {
    /// The Confirmation Request of a Pending Subscription, carrying the token to present.
    ConfirmationRequest {
        subscription_id: SubscriptionId,
        token: ConfirmationToken,
    },
}

impl OutboxPayload for NewsletterOutbox {
    fn kind(&self) -> OutboxKind {
        match self {
            NewsletterOutbox::ConfirmationRequest { .. } => OutboxKind::ConfirmationRequest,
        }
    }

    fn subject_id(&self) -> Uuid {
        match self {
            NewsletterOutbox::ConfirmationRequest {
                subscription_id, ..
            } => subscription_id.as_uuid(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmation_request_is_about_its_subscription() {
        let subscription_id = SubscriptionId::new();
        let payload = NewsletterOutbox::ConfirmationRequest {
            subscription_id,
            token: ConfirmationToken::generate(),
        };

        assert_eq!(payload.kind(), OutboxKind::ConfirmationRequest);
        assert_eq!(payload.subject_id(), subscription_id.as_uuid());
    }
}
