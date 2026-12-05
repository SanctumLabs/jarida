//! Routes each claimed outbox message to the context handler that owns its kind.

use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// The one delivery handler the relay runs: it owns every kind its context handlers own, and
/// hands a message to the handler whose `kinds()` hold its kind. Each later context adds a
/// handler here.
#[derive(Debug, Clone)]
pub struct EmailDelivery<N: DeliveryHandlerPort> {
    newsletter: N,
}

impl<N: DeliveryHandlerPort> EmailDelivery<N> {
    pub fn new(newsletter: N) -> Self {
        Self { newsletter }
    }
}

impl<N: DeliveryHandlerPort> DeliveryHandlerPort for EmailDelivery<N> {
    fn kinds(&self) -> Vec<OutboxKind> {
        self.newsletter.kinds()
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        if self.newsletter.kinds().contains(&message.kind) {
            return self.newsletter.deliver(message).await;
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

    #[derive(Debug, Clone)]
    struct Owns(Vec<OutboxKind>);

    impl DeliveryHandlerPort for Owns {
        fn kinds(&self) -> Vec<OutboxKind> {
            self.0.clone()
        }

        async fn deliver(&self, _message: &ClaimedMessage) -> DeliveryResult {
            DeliveryResult::Delivered
        }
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
        let delivery = EmailDelivery::new(Owns(vec![OutboxKind::ConfirmationRequest]));

        assert_eq!(delivery.kinds(), vec![OutboxKind::ConfirmationRequest]);
    }

    #[tokio::test]
    async fn an_owned_kind_goes_to_its_handler() {
        let delivery = EmailDelivery::new(Owns(vec![OutboxKind::ConfirmationRequest]));

        let result = delivery
            .deliver(&message(OutboxKind::ConfirmationRequest))
            .await;

        assert_eq!(result, DeliveryResult::Delivered);
    }

    #[tokio::test]
    async fn a_kind_no_handler_owns_is_dead() {
        let delivery = EmailDelivery::new(Owns(vec![OutboxKind::ConfirmationRequest]));

        let result = delivery.deliver(&message(OutboxKind::AdminInvite)).await;

        assert_eq!(
            result,
            DeliveryResult::Dead("no handler for admin_invite".to_string())
        );
    }
}
