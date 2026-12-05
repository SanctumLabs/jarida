use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::outbox::values::outbox_payload::OutboxPayload;

#[derive(Debug, Clone)]
pub struct OutboxMessage<P: OutboxPayload> {
    id: OutboxMessageId,
    payload: P,
}

impl<P: OutboxPayload> OutboxMessage<P> {
    pub fn new(payload: P) -> Self {
        Self {
            id: OutboxMessageId::new(),
            payload,
        }
    }

    pub fn id(&self) -> OutboxMessageId {
        self.id
    }

    pub fn payload(&self) -> &P {
        &self.payload
    }
}

#[cfg(test)]
mod outbox_message_tests {
    use super::*;
    use crate::domain::outbox::values::outbox_kind::OutboxKind;

    #[derive(Clone)]
    struct Ping(uuid::Uuid);
    impl OutboxPayload for Ping {
        fn kind(&self) -> OutboxKind {
            OutboxKind::AdminInvite
        }
        fn subject_id(&self) -> uuid::Uuid {
            self.0
        }
    }

    #[test]
    fn a_new_message_gets_a_fresh_id_and_keeps_its_payload() {
        let subject = uuid::Uuid::new_v4();
        let a = OutboxMessage::new(Ping(subject));
        let b = OutboxMessage::new(Ping(subject));
        assert_ne!(a.id(), b.id());
        assert_eq!(a.payload().subject_id(), subject);
    }
}
