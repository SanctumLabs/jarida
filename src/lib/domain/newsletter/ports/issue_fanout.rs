use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use std::time::Duration;
use uuid::Uuid;

/// A worker's hold on one Issue's fan-out, until its lease runs out without progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanoutClaim {
    pub issue_id: IssueId,
    pub newsletter_id: NewsletterId,
    /// Fences every write of this claim: once another worker claims the fan-out, they are refused.
    pub claim_id: Uuid,
}

/// What one chunk of a fan-out came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkOutcome {
    /// A full chunk was recorded; more of the Audience may remain.
    More,
    /// The last chunk was recorded and the Issue is Sent.
    Finished,
    /// The Issue is no longer Sending (an Account Cancelled it), so the fan-out ended.
    Stopped,
    /// The Newsletter is no longer Published (Unpublished, Deleted, or its Publisher Suspended),
    /// so the fan-out Cancelled the Issue and ended. Issue Emails already recorded are Discarded
    /// at delivery.
    Withdrawn,
    /// Another worker holds the fan-out now; nothing was written.
    Lost,
}

/// The Audit Events a chunk may store, built by the domain so it names the Actor.
#[derive(Debug, Clone)]
pub struct FanoutEvents {
    /// Stored when the last chunk marks the Issue Sent.
    pub finished: AuditEvent,
    /// Stored when the fan-out Cancels the Issue because its Newsletter is no longer Published.
    pub withdrawn: AuditEvent,
}

/// The progress of Sent Issues' fan-outs: recording one Issue Email per Subscription in the
/// Audience, in chunks, each in its own transaction.
///
/// The Audience of an Issue is the Subscriptions of its Newsletter that are Confirmed now and were
/// Confirmed at or before the Issue was Sent.
pub trait IssueFanoutPort: Send + Sync + Clone + 'static {
    /// Claims the oldest unfinished fan-out that no live claim holds, for `lease`.
    fn claim(
        &self,
        lease: Duration,
    ) -> impl Future<Output = Result<Option<FanoutClaim>, anyhow::Error>> + Send;

    /// Records the next `chunk_size` Issue Emails of the claimed fan-out and renews the lease, in
    /// one transaction.
    ///
    /// - A replayed chunk (its Issue Emails already recorded) records nothing again.
    /// - A chunk shorter than `chunk_size` is the last: the Issue becomes Sent, `events.finished`
    ///   is stored as its Audit Event, and the fan-out ends ([ChunkOutcome::Finished]).
    /// - An Issue that is no longer Sending ends the fan-out with nothing recorded
    ///   ([ChunkOutcome::Stopped]).
    /// - An Issue whose Newsletter is no longer Published is Cancelled with no Account,
    ///   `events.withdrawn` is stored, nothing is recorded, and the fan-out ends
    ///   ([ChunkOutcome::Withdrawn]).
    /// - A claim another worker has taken over writes nothing ([ChunkOutcome::Lost]).
    fn record_chunk(
        &self,
        claim: &FanoutClaim,
        chunk_size: u32,
        lease: Duration,
        events: &FanoutEvents,
    ) -> impl Future<Output = Result<ChunkOutcome, anyhow::Error>> + Send;
}
