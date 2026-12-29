//! What the newsletter context asks the outbox to deliver.

use uuid::Uuid;

use crate::domain::newsletter::entities::id::{IssueId, SubscriptionId};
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
    /// One Subscriber's copy of a Sent Issue. Recorded by the fan-out, one per Subscription in
    /// the Audience.
    IssueEmail {
        issue_id: IssueId,
        subscription_id: SubscriptionId,
    },
}

impl OutboxPayload for NewsletterOutbox {
    fn kind(&self) -> OutboxKind {
        match self {
            NewsletterOutbox::ConfirmationRequest { .. } => OutboxKind::ConfirmationRequest,
            NewsletterOutbox::IssueEmail { .. } => OutboxKind::NewsletterIssue,
        }
    }

    fn subject_id(&self) -> Uuid {
        match self {
            NewsletterOutbox::ConfirmationRequest {
                subscription_id, ..
            }
            | NewsletterOutbox::IssueEmail {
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

    #[test]
    fn an_issue_email_is_about_its_subscription() {
        let subscription_id = SubscriptionId::new();
        let payload = NewsletterOutbox::IssueEmail {
            issue_id: IssueId::new(),
            subscription_id,
        };

        assert_eq!(payload.kind(), OutboxKind::NewsletterIssue);
        assert_eq!(payload.subject_id(), subscription_id.as_uuid());
    }
}
