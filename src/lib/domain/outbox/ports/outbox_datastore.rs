use std::future::Future;

use chrono::TimeDelta;
use uuid::Uuid;

use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::Completion;
use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// Why a completion was not stored.
#[derive(Debug, thiserror::Error)]
pub enum CompleteError {
    /// The lease expired and another relay took the row, or the row is gone. The caller skips it.
    #[error("the claim on this message is no longer held")]
    ClaimLost,
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// The relay's side of the outbox store. Recording a message is not here: each context's
/// datastore records it inside its own transaction.
pub trait OutboxDatastorePort: Send + Sync + Clone + 'static {
    /// Claims up to `batch` due messages of the given `kinds`, leasing each for `lease`. Concurrent
    /// claims get disjoint rows. Every time comparison uses the database clock.
    fn claim_due(
        &self,
        batch: u32,
        lease: TimeDelta,
        kinds: &[OutboxKind],
    ) -> impl Future<Output = Result<Vec<ClaimedMessage>, anyhow::Error>> + Send;

    /// Completes a claimed message, fenced by its claim: [CompleteError::ClaimLost] when `claim`
    /// is no longer the row's claim.
    fn complete(
        &self,
        id: &OutboxMessageId,
        claim: &ClaimId,
        completion: &Completion,
    ) -> impl Future<Output = Result<(), CompleteError>> + Send;

    /// The newest message about `subject_id` of one of `kinds` recorded after `after_seq`,
    /// whatever its status.
    fn find_newer(
        &self,
        subject_id: Uuid,
        kinds: &[OutboxKind],
        after_seq: i64,
    ) -> impl Future<Output = Result<Option<(OutboxKind, OutboxMessageId)>, anyhow::Error>> + Send;
}
