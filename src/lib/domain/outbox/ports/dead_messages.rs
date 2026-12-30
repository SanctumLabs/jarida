use std::future::Future;

use crate::domain::audit::AuditEvent;
use crate::domain::outbox::values::redrive::{
    DeadFilter, DeadMessage, RedriveTarget, RedriveWindows, Redriven,
};
use crate::domain::shared::ids::AccountId;

/// The Dead messages in the outbox store.
pub trait DeadMessagesPort: Send + Sync + Clone + 'static {
    /// Up to `limit` Dead messages that match `filter`, newest first, recorded before `before`
    /// (a [`DeadMessage::seq`]) if given.
    fn list(
        &self,
        filter: &DeadFilter,
        before: Option<i64>,
        limit: u32,
        windows: &RedriveWindows,
    ) -> impl Future<Output = Result<Vec<DeadMessage>, anyhow::Error>> + Send;

    /// Makes up to `at_most` of the Dead messages in `target` pending and due again, oldest
    /// first, under the same ids and with every attempt ahead of them. With `windows`, a message
    /// older than its window is left Dead; without, age does not matter.
    ///
    /// Stores `event` in the same transaction, with the number re-driven as its detail
    /// `redriven`, unless nothing was.
    fn redrive(
        &self,
        target: &RedriveTarget,
        windows: Option<&RedriveWindows>,
        at_most: u32,
        event: AuditEvent,
    ) -> impl Future<Output = Result<Redriven, anyhow::Error>> + Send;
}

/// Looking into Dead messages and sending them again, as consumed by inbound adapters. For staff
/// only: the admin API lets no one else in.
pub trait DeadMessageServicePort: Send + Sync + Clone + 'static {
    /// As [`DeadMessagesPort::list`].
    fn list_dead(
        &self,
        filter: &DeadFilter,
        before: Option<i64>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DeadMessage>, anyhow::Error>> + Send;

    /// Re-drives the Dead messages in `target` on behalf of `by`: the relay delivers them as it
    /// does any other, so every rule checked at send time still applies. Messages a second copy
    /// of which might be sent are held back, unless `accept_duplicates`.
    fn redrive(
        &self,
        by: AccountId,
        target: &RedriveTarget,
        accept_duplicates: bool,
    ) -> impl Future<Output = Result<Redriven, anyhow::Error>> + Send;
}
