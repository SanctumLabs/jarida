//! Looking into the messages that ended Dead, and sending them again.

use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::outbox::ports::dead_messages::{DeadMessageServicePort, DeadMessagesPort};
use crate::domain::outbox::values::redrive::{
    DeadFilter, DeadMessage, RedriveTarget, RedriveWindows, Redriven,
};
use crate::domain::shared::ids::AccountId;

/// How many messages one re-drive takes at most, so it stays one short transaction.
pub const MAX_REDRIVEN: u32 = 10_000;

#[derive(Debug, Clone)]
pub struct DeadMessageService<D: DeadMessagesPort> {
    messages: D,
    windows: RedriveWindows,
}

impl<D: DeadMessagesPort> DeadMessageService<D> {
    pub fn new(messages: D, windows: RedriveWindows) -> Self {
        Self { messages, windows }
    }
}

impl<D: DeadMessagesPort> DeadMessageServicePort for DeadMessageService<D> {
    async fn list_dead(
        &self,
        filter: &DeadFilter,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<DeadMessage>, anyhow::Error> {
        self.messages
            .list(filter, before, limit, &self.windows)
            .await
    }

    async fn redrive(
        &self,
        by: AccountId,
        target: &RedriveTarget,
        accept_duplicates: bool,
    ) -> Result<Redriven, anyhow::Error> {
        let windows = (!accept_duplicates).then_some(&self.windows);
        let event = event(by, target, accept_duplicates);
        self.messages
            .redrive(target, windows, MAX_REDRIVEN, event)
            .await
    }
}

fn event(by: AccountId, target: &RedriveTarget, accept_duplicates: bool) -> AuditEvent {
    let mut event = AuditEvent::now(
        Actor::Account(by),
        AuditAction::OutboxRedriven,
        Resource::dead_messages(),
    )
    .with_detail("accept_duplicates", accept_duplicates.to_string());
    if let Some(ids) = target.ids() {
        let ids: Vec<_> = ids.iter().map(|id| id.as_uuid().to_string()).collect();
        event = event.with_detail("ids", ids.join(","));
    }
    if let Some(filter) = target.filter() {
        if let Some(kind) = filter.kind() {
            event = event.with_detail("kind", kind.as_str());
        }
        if let Some(issue) = filter.issue_id() {
            event = event.with_detail("issue_id", issue.to_string());
        }
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::outbox::values::ids::OutboxMessageId;
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use chrono::TimeDelta;
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    const WINDOWS: RedriveWindows = RedriveWindows {
        transactional: TimeDelta::hours(21),
        bulk: TimeDelta::hours(20),
    };

    /// The windows, the most messages and the event of one re-drive.
    type Asked = (Option<RedriveWindows>, u32, AuditEvent);

    #[derive(Clone, Default)]
    struct Recording(Arc<Mutex<Vec<Asked>>>);

    impl DeadMessagesPort for Recording {
        async fn list(
            &self,
            _: &DeadFilter,
            _: Option<i64>,
            _: u32,
            windows: &RedriveWindows,
        ) -> Result<Vec<DeadMessage>, anyhow::Error> {
            assert_eq!(windows, &WINDOWS);
            Ok(vec![])
        }

        async fn redrive(
            &self,
            _: &RedriveTarget,
            windows: Option<&RedriveWindows>,
            at_most: u32,
            event: AuditEvent,
        ) -> Result<Redriven, anyhow::Error> {
            self.0
                .lock()
                .unwrap()
                .push((windows.copied(), at_most, event));
            Ok(Redriven {
                redriven: 1,
                held_back: 0,
                more: false,
            })
        }
    }

    async fn redrive(target: RedriveTarget, accept: bool) -> (Option<RedriveWindows>, AuditEvent) {
        let messages = Recording::default();
        let by = AccountId::new();
        DeadMessageService::new(messages.clone(), WINDOWS)
            .redrive(by, &target, accept)
            .await
            .unwrap();
        let (windows, at_most, event) = messages.0.lock().unwrap().remove(0);
        assert_eq!(at_most, MAX_REDRIVEN);
        assert_eq!(event.actor(), &Actor::Account(by));
        assert_eq!(event.action(), AuditAction::OutboxRedriven);
        (windows, event)
    }

    #[tokio::test]
    async fn old_messages_are_held_back_unless_duplicates_are_accepted() {
        let target = || RedriveTarget::messages(vec![OutboxMessageId::new()]).unwrap();

        let (windows, event) = redrive(target(), false).await;
        assert_eq!(windows, Some(WINDOWS));
        assert_eq!(event.details()["accept_duplicates"], "false");

        let (windows, event) = redrive(target(), true).await;
        assert_eq!(windows, None);
        assert_eq!(event.details()["accept_duplicates"], "true");
    }

    #[tokio::test]
    async fn the_event_says_what_was_asked_for() {
        let (a, b) = (OutboxMessageId::new(), OutboxMessageId::new());
        let (_, event) = redrive(RedriveTarget::messages(vec![a, b]).unwrap(), false).await;
        assert_eq!(
            event.details()["ids"],
            format!("{},{}", a.as_uuid(), b.as_uuid())
        );

        let issue = Uuid::new_v4();
        let filter = DeadFilter::new(Some(OutboxKind::NewsletterIssue), Some(issue)).unwrap();
        let (_, event) = redrive(RedriveTarget::matching(filter).unwrap(), false).await;
        assert_eq!(event.details()["kind"], "newsletter_issue");
        assert_eq!(event.details()["issue_id"], issue.to_string());
    }
}
