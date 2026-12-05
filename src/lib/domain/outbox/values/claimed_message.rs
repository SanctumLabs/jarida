use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use uuid::Uuid;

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
