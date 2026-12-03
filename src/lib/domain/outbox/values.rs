//! Values of the outbox: identifiers, the closed set of kinds, and the delivery outcomes.

use std::fmt;

use chrono::TimeDelta;
use uuid::Uuid;

use crate::domain::shared::ids::define_id;

define_id!(OutboxMessageId);
define_id!(ClaimId);

/// What an outbox row is for. A closed set, constrained twice: here and by the `CHECK` on
/// `outbox_messages.kind`. Adding a kind is a migration widening the `CHECK`, a payload variant
/// and its delivery rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutboxKind {
    ConfirmationRequest,
    AdminInvite,
    PublisherVerification,
    PublisherAlreadyRegistered,
    PublisherVerified,
    PublisherRejected,
    PublisherSuspended,
    PublisherReinstated,
}

impl OutboxKind {
    pub const ALL: [OutboxKind; 8] = [
        OutboxKind::ConfirmationRequest,
        OutboxKind::AdminInvite,
        OutboxKind::PublisherVerification,
        OutboxKind::PublisherAlreadyRegistered,
        OutboxKind::PublisherVerified,
        OutboxKind::PublisherRejected,
        OutboxKind::PublisherSuspended,
        OutboxKind::PublisherReinstated,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            OutboxKind::ConfirmationRequest => "confirmation_request",
            OutboxKind::AdminInvite => "admin_invite",
            OutboxKind::PublisherVerification => "publisher_verification",
            OutboxKind::PublisherAlreadyRegistered => "publisher_already_registered",
            OutboxKind::PublisherVerified => "publisher_verified",
            OutboxKind::PublisherRejected => "publisher_rejected",
            OutboxKind::PublisherSuspended => "publisher_suspended",
            OutboxKind::PublisherReinstated => "publisher_reinstated",
        }
    }

    pub fn parse(s: &str) -> Option<OutboxKind> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == s)
    }

    /// Lower is sooner. Every kind is transactional (0); 10 is reserved for bulk Issues.
    pub fn priority(&self) -> i16 {
        0
    }
}

/// A message the application owes. Every payload names its kind and the row it is about.
pub trait OutboxPayload: Clone + Send + Sync + 'static {
    fn kind(&self) -> OutboxKind;
    fn subject_id(&self) -> Uuid;
}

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

/// A payload as the adapter stored it. The domain never reads `json`.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedPayload {
    pub version: i16,
    pub json: String,
}

impl fmt::Debug for EncodedPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncodedPayload")
            .field("version", &self.version)
            .field("len", &self.json.len())
            .finish()
    }
}

/// A row claimed by a relay, with the fencing token of that claim.
#[derive(Debug, Clone)]
pub struct ClaimedMessage {
    pub id: OutboxMessageId,
    pub claim_id: ClaimId,
    pub seq: i64,
    pub kind: OutboxKind,
    pub subject_id: Uuid,
    pub attempts: u32,
    pub payload: EncodedPayload,
}

/// A failed send. The text never includes a response body, an address or a token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("retryable send failure: {0}")]
    Retryable(String),
    #[error("send rejected: {0}")]
    Rejected(String),
}

/// What a delivery handler decided about one claimed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryResult {
    Delivered,
    Discarded(String),
    Dead(String),
    Retryable(String),
}

impl From<SendError> for DeliveryResult {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Retryable(reason) => DeliveryResult::Retryable(reason),
            SendError::Rejected(reason) => DeliveryResult::Dead(reason),
        }
    }
}

/// How the relay completes a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    Delivered,
    Discarded(String),
    Dead(String),
    RetryIn { delay: TimeDelta, error: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_name() {
        for kind in OutboxKind::ALL {
            assert_eq!(OutboxKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(OutboxKind::parse("newsletter_issue"), None);
    }

    #[test]
    fn kind_names_match_the_migration() {
        let names: Vec<_> = OutboxKind::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "confirmation_request",
                "admin_invite",
                "publisher_verification",
                "publisher_already_registered",
                "publisher_verified",
                "publisher_rejected",
                "publisher_suspended",
                "publisher_reinstated"
            ]
        );
    }

    #[test]
    fn every_kind_is_transactional_priority() {
        for kind in OutboxKind::ALL {
            assert_eq!(kind.priority(), 0);
        }
    }

    #[test]
    fn a_rejection_is_dead_and_a_retryable_failure_is_retryable() {
        assert_eq!(
            DeliveryResult::from(SendError::Rejected("bad".into())),
            DeliveryResult::Dead("bad".into())
        );
        assert_eq!(
            DeliveryResult::from(SendError::Retryable("later".into())),
            DeliveryResult::Retryable("later".into())
        );
    }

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

    #[test]
    fn an_encoded_payload_debugs_without_its_json() {
        let p = EncodedPayload {
            version: 1,
            json: r#"{"token":"secret"}"#.into(),
        };
        let shown = format!("{p:?}");
        assert!(!shown.contains("secret"));
        assert!(shown.contains('1'));
        assert!(shown.contains("18"));
    }
}
