/*!
The fan-out of a Sent Issue: one Issue Email recorded in the outbox per Subscription in its
Audience, a chunk at a time. Send starts it (see [IssueServicePort::send]); a worker drives it with
[IssueFanout::fan_out_next]; the outbox relay delivers what it records.

[IssueServicePort::send]: crate::domain::newsletter::ports::issue_service::IssueServicePort::send
*/

use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::ports::issue_fanout::{
    ChunkOutcome, FanoutClaim, FanoutEvents, IssueFanoutPort,
};
use std::time::Duration;

/// The Actor of the Audit Event that marks an Issue Sent once its fan-out ends.
pub const FANOUT_ACTOR: Actor = Actor::System {
    process: "issue_fanout",
};

#[derive(Debug, Clone)]
pub struct IssueFanout<F: IssueFanoutPort> {
    fanouts: F,
    chunk_size: u32,
    lease: Duration,
}

impl<F: IssueFanoutPort> IssueFanout<F> {
    pub fn new(fanouts: F, chunk_size: u32, lease: Duration) -> Self {
        Self {
            fanouts,
            chunk_size,
            lease,
        }
    }

    /// Claims one unfinished fan-out and drives it until it ends or is lost. Returns whether
    /// there was one to claim, so an idle worker knows to wait.
    ///
    /// # Errors
    ///
    /// A failed claim or chunk. A failed chunk wrote nothing; the claim lapses with its lease and
    /// the fan-out resumes from its last recorded chunk.
    pub async fn fan_out_next(&self) -> Result<Option<ChunkOutcome>, anyhow::Error> {
        let Some(claim) = self.fanouts.claim(self.lease).await? else {
            return Ok(None);
        };
        loop {
            let outcome = self
                .fanouts
                .record_chunk(&claim, self.chunk_size, self.lease, &events(&claim))
                .await?;
            if outcome != ChunkOutcome::More {
                return Ok(Some(outcome));
            }
        }
    }
}

fn events(claim: &FanoutClaim) -> FanoutEvents {
    let event = |action| {
        AuditEvent::now(FANOUT_ACTOR, action, Resource::issue(&claim.issue_id))
            .with_detail("newsletter_id", claim.newsletter_id.as_uuid().to_string())
    };
    FanoutEvents {
        finished: event(AuditAction::IssueFinishedSending),
        withdrawn: event(AuditAction::IssueCancelled)
            .with_detail("reason", "newsletter_not_published"),
    }
}

#[cfg(test)]
mod tests {
    use super::{FANOUT_ACTOR, IssueFanout};
    use crate::domain::audit::AuditAction;
    use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
    use crate::domain::newsletter::ports::issue_fanout::{
        ChunkOutcome, FanoutClaim, FanoutEvents, IssueFanoutPort,
    };
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct Scripted {
        claim: Option<FanoutClaim>,
        outcomes: Arc<Mutex<VecDeque<ChunkOutcome>>>,
        events: Arc<Mutex<Vec<FanoutEvents>>>,
    }

    impl IssueFanoutPort for Scripted {
        async fn claim(&self, _lease: Duration) -> Result<Option<FanoutClaim>, anyhow::Error> {
            Ok(self.claim.clone())
        }

        async fn record_chunk(
            &self,
            _claim: &FanoutClaim,
            chunk_size: u32,
            _lease: Duration,
            events: &FanoutEvents,
        ) -> Result<ChunkOutcome, anyhow::Error> {
            assert_eq!(chunk_size, 2);
            self.events.lock().unwrap().push(events.clone());
            Ok(self.outcomes.lock().unwrap().pop_front().unwrap())
        }
    }

    fn scripted(outcomes: &[ChunkOutcome]) -> Scripted {
        Scripted {
            claim: Some(FanoutClaim {
                issue_id: IssueId::new(),
                newsletter_id: NewsletterId::new(),
                claim_id: Uuid::new_v4(),
            }),
            outcomes: Arc::new(Mutex::new(outcomes.iter().copied().collect())),
            events: Arc::default(),
        }
    }

    #[tokio::test]
    async fn nothing_to_claim_is_none() {
        let fanout = IssueFanout::new(Scripted::default(), 2, Duration::from_secs(60));

        assert_eq!(fanout.fan_out_next().await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_claimed_fan_out_is_driven_until_it_ends() {
        for end in [
            ChunkOutcome::Finished,
            ChunkOutcome::Stopped,
            ChunkOutcome::Withdrawn,
            ChunkOutcome::Lost,
        ] {
            let port = scripted(&[ChunkOutcome::More, ChunkOutcome::More, end]);
            let fanout = IssueFanout::new(port.clone(), 2, Duration::from_secs(60));

            assert_eq!(fanout.fan_out_next().await.unwrap(), Some(end));
            assert!(port.outcomes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn the_events_name_the_fan_out_and_the_issue() {
        let port = scripted(&[ChunkOutcome::Finished]);
        let claim = port.claim.clone().unwrap();
        IssueFanout::new(port.clone(), 2, Duration::from_secs(60))
            .fan_out_next()
            .await
            .unwrap();

        let events = port.events.lock().unwrap();
        let FanoutEvents {
            finished,
            withdrawn,
        } = &events[0];
        assert_eq!(finished.action(), AuditAction::IssueFinishedSending);
        assert_eq!(withdrawn.action(), AuditAction::IssueCancelled);
        assert_eq!(
            withdrawn.details().get("reason").map(String::as_str),
            Some("newsletter_not_published")
        );
        for event in [finished, withdrawn] {
            assert_eq!(event.actor(), &FANOUT_ACTOR);
            assert_eq!(event.resource().id(), claim.issue_id.as_uuid().to_string());
            assert_eq!(
                event.details().get("newsletter_id"),
                Some(&claim.newsletter_id.as_uuid().to_string())
            );
        }
    }
}
