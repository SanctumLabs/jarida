//! Routes each claimed outbox message to the context handler that owns its kind.

use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// The one delivery handler the relay runs: it owns every kind its context handlers own, and
/// hands a message to the handler whose `kinds()` hold its kind. Each later context adds a
/// handler here.
#[derive(Debug, Clone)]
pub struct EmailDelivery<N, I, A> {
    newsletter: N,
    issues: I,
    access: A,
}

impl<N: DeliveryHandlerPort, I: DeliveryHandlerPort, A: DeliveryHandlerPort>
    EmailDelivery<N, I, A>
{
    pub fn new(newsletter: N, issues: I, access: A) -> Self {
        Self {
            newsletter,
            issues,
            access,
        }
    }
}

impl<N: DeliveryHandlerPort, I: DeliveryHandlerPort, A: DeliveryHandlerPort> DeliveryHandlerPort
    for EmailDelivery<N, I, A>
{
    fn kinds(&self) -> Vec<OutboxKind> {
        let mut kinds = self.newsletter.kinds();
        kinds.extend(self.issues.kinds());
        kinds.extend(self.access.kinds());
        kinds
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        if self.newsletter.kinds().contains(&message.kind) {
            return self.newsletter.deliver(message).await;
        }
        if self.issues.kinds().contains(&message.kind) {
            return self.issues.deliver(message).await;
        }
        if self.access.kinds().contains(&message.kind) {
            return self.access.deliver(message).await;
        }
        // Unreachable while only owned kinds are claimed.
        DeliveryResult::Dead(format!("no handler for {}", message.kind.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::EmailDelivery;
    use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
    use crate::domain::outbox::values::claimed_message::ClaimedMessage;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::enums::DeliveryResult;
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use uuid::Uuid;

    /// Owns `kinds` and answers every message `Discarded` with its own `name`, so a test sees
    /// which handler a message went to.
    #[derive(Debug, Clone)]
    struct Owns(&'static str, Vec<OutboxKind>);

    impl DeliveryHandlerPort for Owns {
        fn kinds(&self) -> Vec<OutboxKind> {
            self.1.clone()
        }

        async fn deliver(&self, _message: &ClaimedMessage) -> DeliveryResult {
            DeliveryResult::Discarded(self.0.to_string())
        }
    }

    fn delivery() -> EmailDelivery<Owns, Owns, Owns> {
        EmailDelivery::new(
            Owns("newsletter", vec![OutboxKind::ConfirmationRequest]),
            Owns("issues", vec![OutboxKind::NewsletterIssue]),
            Owns("access", vec![OutboxKind::AdminInvite]),
        )
    }

    fn message(kind: OutboxKind) -> ClaimedMessage {
        ClaimedMessage {
            id: OutboxMessageId::new(),
            claim_id: ClaimId::new(),
            seq: 1,
            kind,
            subject_id: Uuid::new_v4(),
            attempts: 1,
            payload: EncodedPayload {
                version: 1,
                json: "{}".to_string(),
            },
        }
    }

    #[tokio::test]
    async fn it_owns_the_kinds_its_handlers_own() {
        assert_eq!(
            delivery().kinds(),
            vec![
                OutboxKind::ConfirmationRequest,
                OutboxKind::NewsletterIssue,
                OutboxKind::AdminInvite
            ]
        );
    }

    #[tokio::test]
    async fn each_owned_kind_goes_to_its_own_handler() {
        for (kind, handler) in [
            (OutboxKind::ConfirmationRequest, "newsletter"),
            (OutboxKind::NewsletterIssue, "issues"),
            (OutboxKind::AdminInvite, "access"),
        ] {
            let result = delivery().deliver(&message(kind)).await;

            assert_eq!(result, DeliveryResult::Discarded(handler.to_string()));
        }
    }

    #[tokio::test]
    async fn a_kind_no_handler_owns_is_dead() {
        let result = delivery()
            .deliver(&message(OutboxKind::PublisherVerified))
            .await;

        assert_eq!(
            result,
            DeliveryResult::Dead("no handler for publisher_verified".to_string())
        );
    }
}
