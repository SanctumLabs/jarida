//! Delivers due outbox messages: claims a batch, hands each to the handler and completes it.

use chrono::TimeDelta;

use crate::domain::outbox::ports::delivery_handler::{
    BatchDeliveryHandlerPort, DeliveryHandlerPort,
};
use crate::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
use crate::domain::outbox::retry_schedule::{RetrySchedule, random_jitter};
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::{Completion, DeliveryResult};
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// What a message reports when the handler returned fewer results than it was given.
pub const NO_RESULT: &str = "handler returned no result";

/// PR 1's handler: it owns no kinds, so a relay built on it claims nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDelivery;

impl DeliveryHandlerPort for NoDelivery {
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![]
    }

    async fn deliver(&self, _message: &ClaimedMessage) -> DeliveryResult {
        DeliveryResult::Delivered
    }
}

pub struct OutboxService<D: OutboxDatastorePort, H: BatchDeliveryHandlerPort> {
    datastore: D,
    handler: H,
    schedule: RetrySchedule,
    batch_size: u32,
    lease: TimeDelta,
    throttles: Throttles,
}

/// How a lane treats a message the email service throttled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Throttles {
    /// As any retryable failure: it costs the attempt. The transactional lane's handling.
    Count,
    /// It costs no attempt, and the tick reports the wait so the lane pauses. The bulk lane's.
    Refund,
}

/// What one tick did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tick {
    /// How many messages it claimed.
    pub claimed: usize,
    /// The longest wait the email service asked for, on a lane that refunds throttles: the lane
    /// claims nothing more until it has passed.
    pub pause: Option<TimeDelta>,
}

impl<D: OutboxDatastorePort, H: BatchDeliveryHandlerPort> OutboxService<D, H> {
    pub fn new(
        datastore: D,
        handler: H,
        schedule: RetrySchedule,
        batch_size: u32,
        lease: TimeDelta,
    ) -> Self {
        Self {
            datastore,
            handler,
            schedule,
            batch_size,
            lease,
            throttles: Throttles::Count,
        }
    }

    /// Gives back the attempt of a message the email service throttled, and reports the wait
    /// it asked for so the lane pauses. For the bulk lane, where a rate limit would otherwise
    /// push thousands of messages towards Dead for no fault of theirs.
    #[must_use]
    pub fn refunding_throttles(mut self) -> Self {
        self.throttles = Throttles::Refund;
        self
    }

    /// How many messages one tick claims at most.
    pub fn batch_size(&self) -> u32 {
        self.batch_size
    }

    /// Claims one batch and delivers it. Returns how many messages it claimed.
    ///
    /// A message claimed past its last attempt ends Dead unsent; the rest go to the handler in
    /// parts of its [`BatchDeliveryHandlerPort::part_size`], and each is completed with its own
    /// result before the next part starts. Once `stopping` says so, the parts not started are
    /// released for another instance to claim at once.
    pub async fn deliver_due(
        &self,
        stopping: impl Fn() -> bool + Send,
    ) -> Result<Tick, anyhow::Error> {
        let kinds = self.handler.kinds();
        if kinds.is_empty() {
            return Ok(Tick::default());
        }
        let claimed = self
            .datastore
            .claim_due(self.batch_size, self.lease, &kinds)
            .await?;
        let count = claimed.len();
        let max_attempts = self.schedule.max_attempts();
        let (exhausted, due): (Vec<_>, Vec<_>) = claimed
            .into_iter()
            .partition(|message| message.attempts > max_attempts);
        for message in &exhausted {
            self.complete(message, Completion::Dead("attempts exhausted".to_string()))
                .await;
        }
        let mut tick = Tick {
            claimed: count,
            pause: None,
        };
        for part in due.chunks(self.handler.part_size().max(1)) {
            if stopping() {
                for message in part {
                    self.complete(message, Completion::Released).await;
                }
                continue;
            }
            let mut results = self.handler.deliver_batch(part).await.into_iter();
            for message in part {
                let result = results
                    .next()
                    .unwrap_or_else(|| DeliveryResult::Retryable(NO_RESULT.to_string()));
                let completion = self.completion_for(message, result);
                if let Completion::Throttled { delay, .. } = &completion {
                    tick.pause = tick.pause.max(Some(*delay));
                }
                self.complete(message, completion).await;
            }
        }
        Ok(tick)
    }

    async fn complete(&self, message: &ClaimedMessage, completion: Completion) {
        if let Completion::Dead(reason) = &completion {
            tracing::error!(
                message_id = %message.id.as_uuid(),
                kind = message.kind.as_str(),
                subject_id = %message.subject_id,
                reason = %reason,
                "an outbox message ended dead"
            );
        }
        match self
            .datastore
            .complete(&message.id, &message.claim_id, &completion)
            .await
        {
            Ok(()) => {}
            Err(CompleteError::ClaimLost) => tracing::warn!(
                message_id = %message.id.as_uuid(),
                "the claim on an outbox message was lost; skipping it"
            ),
            Err(CompleteError::Unknown(error)) => tracing::error!(
                message_id = %message.id.as_uuid(),
                error = ?error,
                "failed to complete an outbox message"
            ),
        }
    }

    fn completion_for(&self, message: &ClaimedMessage, result: DeliveryResult) -> Completion {
        match result {
            DeliveryResult::Delivered => Completion::Delivered,
            DeliveryResult::Discarded(reason) => Completion::Discarded(reason),
            DeliveryResult::Dead(reason) => Completion::Dead(reason),
            DeliveryResult::Retryable(error)
                if message.attempts >= self.schedule.max_attempts() =>
            {
                Completion::Dead(format!("retries exhausted: {error}"))
            }
            DeliveryResult::Retryable(error) => Completion::RetryIn {
                delay: self.schedule.delay_after(message.attempts, random_jitter()),
                error,
            },
            DeliveryResult::Throttled { retry_after } => {
                let delay = retry_after.clamp(TimeDelta::zero(), self.schedule.cap());
                let error = format!("throttled for {} s", delay.num_seconds());
                match self.throttles {
                    Throttles::Refund => Completion::Throttled {
                        delay,
                        error,
                        refund_window: self.schedule.refund_window(delay),
                    },
                    Throttles::Count if message.attempts >= self.schedule.max_attempts() => {
                        Completion::Dead(format!("retries exhausted: {error}"))
                    }
                    Throttles::Count => Completion::RetryIn {
                        delay: delay
                            .max(self.schedule.delay_after(message.attempts, random_jitter())),
                        error,
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use uuid::Uuid;

    use super::*;
    use crate::domain::outbox::ports::delivery_handler::Serial;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};

    #[derive(Clone, Default)]
    struct FakeDatastore {
        state: Arc<Mutex<FakeState>>,
    }

    #[derive(Default)]
    struct FakeState {
        queue: Vec<ClaimedMessage>,
        claims: Vec<Vec<OutboxKind>>,
        completed: Vec<(OutboxMessageId, Completion)>,
        lose_claim_for: Vec<OutboxMessageId>,
    }

    impl FakeDatastore {
        fn with(messages: Vec<ClaimedMessage>) -> Self {
            let fake = Self::default();
            fake.state.lock().unwrap().queue = messages;
            fake
        }
        fn lose_claim_on(&self, id: OutboxMessageId) {
            self.state.lock().unwrap().lose_claim_for.push(id);
        }
        fn completed(&self) -> Vec<(OutboxMessageId, Completion)> {
            self.state.lock().unwrap().completed.clone()
        }
        fn claims(&self) -> Vec<Vec<OutboxKind>> {
            self.state.lock().unwrap().claims.clone()
        }
    }

    impl OutboxDatastorePort for FakeDatastore {
        async fn claim_due(
            &self,
            batch: u32,
            _lease: TimeDelta,
            kinds: &[OutboxKind],
        ) -> Result<Vec<ClaimedMessage>, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            state.claims.push(kinds.to_vec());
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut state.queue)
                .into_iter()
                .partition(|m| kinds.contains(&m.kind));
            let take = (batch as usize).min(mine.len());
            let (claimed, left) = mine.split_at(take);
            state.queue = rest.into_iter().chain(left.iter().cloned()).collect();
            Ok(claimed.to_vec())
        }

        async fn complete(
            &self,
            id: &OutboxMessageId,
            _claim: &ClaimId,
            completion: &Completion,
        ) -> Result<(), CompleteError> {
            let mut state = self.state.lock().unwrap();
            if state.lose_claim_for.contains(id) {
                return Err(CompleteError::ClaimLost);
            }
            state.completed.push((*id, completion.clone()));
            Ok(())
        }

        async fn find_newer(
            &self,
            _subject_id: Uuid,
            _kinds: &[OutboxKind],
            _after_seq: i64,
        ) -> Result<Option<(OutboxKind, OutboxMessageId)>, anyhow::Error> {
            Ok(None)
        }
    }

    #[derive(Clone)]
    struct ScriptedHandler {
        kinds: Vec<OutboxKind>,
        results: Arc<Mutex<Vec<DeliveryResult>>>,
        delivered: Arc<Mutex<Vec<OutboxMessageId>>>,
    }

    impl ScriptedHandler {
        fn returning(results: Vec<DeliveryResult>) -> Self {
            Self {
                kinds: OutboxKind::ALL.to_vec(),
                results: Arc::new(Mutex::new(results)),
                delivered: Arc::default(),
            }
        }
        fn only(mut self, kinds: Vec<OutboxKind>) -> Self {
            self.kinds = kinds;
            self
        }
        fn delivered(&self) -> Vec<OutboxMessageId> {
            self.delivered.lock().unwrap().clone()
        }
    }

    impl DeliveryHandlerPort for ScriptedHandler {
        fn kinds(&self) -> Vec<OutboxKind> {
            self.kinds.clone()
        }

        async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
            self.delivered.lock().unwrap().push(message.id);
            self.results.lock().unwrap().remove(0)
        }
    }

    fn message(kind: OutboxKind, attempts: u32) -> ClaimedMessage {
        ClaimedMessage {
            id: OutboxMessageId::new(),
            claim_id: ClaimId::new(),
            seq: 1,
            kind,
            subject_id: Uuid::new_v4(),
            attempts,
            payload: EncodedPayload {
                version: 1,
                json: "{}".into(),
            },
        }
    }

    fn schedule() -> RetrySchedule {
        RetrySchedule::new(
            TimeDelta::seconds(10),
            TimeDelta::hours(1),
            10,
            TimeDelta::seconds(120),
            TimeDelta::hours(24),
        )
        .unwrap()
    }

    fn service(
        datastore: &FakeDatastore,
        handler: &ScriptedHandler,
    ) -> OutboxService<FakeDatastore, Serial<ScriptedHandler>> {
        OutboxService::new(
            datastore.clone(),
            Serial(handler.clone()),
            schedule(),
            5,
            TimeDelta::seconds(120),
        )
    }

    #[tokio::test]
    async fn a_delivered_message_completes_delivered() {
        let m = message(OutboxKind::AdminInvite, 1);
        let datastore = FakeDatastore::with(vec![m.clone()]);
        let handler = ScriptedHandler::returning(vec![DeliveryResult::Delivered]);

        let claimed = service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap()
            .claimed;

        assert_eq!(claimed, 1);
        assert_eq!(datastore.completed(), vec![(m.id, Completion::Delivered)]);
    }

    #[tokio::test]
    async fn a_discard_and_a_dead_keep_their_reasons() {
        let a = message(OutboxKind::AdminInvite, 1);
        let b = message(OutboxKind::AdminInvite, 1);
        let datastore = FakeDatastore::with(vec![a.clone(), b.clone()]);
        let handler = ScriptedHandler::returning(vec![
            DeliveryResult::Discarded("superseded".into()),
            DeliveryResult::Dead("rejected".into()),
        ]);

        service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap();

        assert_eq!(
            datastore.completed(),
            vec![
                (a.id, Completion::Discarded("superseded".into())),
                (b.id, Completion::Dead("rejected".into())),
            ]
        );
    }

    #[tokio::test]
    async fn a_retryable_failure_is_retried_after_the_scheduled_delay() {
        let m = message(OutboxKind::AdminInvite, 1);
        let datastore = FakeDatastore::with(vec![m.clone()]);
        let handler = ScriptedHandler::returning(vec![DeliveryResult::Retryable("503".into())]);

        service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap();

        let completed = datastore.completed();
        assert_eq!(completed.len(), 1);
        match &completed[0].1 {
            Completion::RetryIn { delay, error } => {
                assert!(*delay >= TimeDelta::seconds(8) && *delay <= TimeDelta::seconds(12));
                assert_eq!(error, "503");
            }
            other => panic!("expected RetryIn, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_last_attempt_ends_dead_with_the_last_error() {
        let m = message(OutboxKind::AdminInvite, 10);
        let datastore = FakeDatastore::with(vec![m.clone()]);
        let handler = ScriptedHandler::returning(vec![DeliveryResult::Retryable("503".into())]);

        service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap();

        assert_eq!(
            datastore.completed(),
            vec![(m.id, Completion::Dead("retries exhausted: 503".into()))]
        );
    }

    #[tokio::test]
    async fn a_message_claimed_past_max_attempts_ends_dead_unsent() {
        let m = message(OutboxKind::AdminInvite, 11);
        let datastore = FakeDatastore::with(vec![m.clone()]);
        let handler = ScriptedHandler::returning(vec![]);

        service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap();

        assert_eq!(
            datastore.completed(),
            vec![(m.id, Completion::Dead("attempts exhausted".into()))]
        );
        assert!(handler.delivered().is_empty());
    }

    #[tokio::test]
    async fn a_lost_claim_is_skipped_and_the_batch_continues() {
        let a = message(OutboxKind::AdminInvite, 1);
        let b = message(OutboxKind::AdminInvite, 1);
        let datastore = FakeDatastore::with(vec![a.clone(), b.clone()]);
        datastore.lose_claim_on(a.id);
        let handler =
            ScriptedHandler::returning(vec![DeliveryResult::Delivered, DeliveryResult::Delivered]);

        let claimed = service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap()
            .claimed;

        assert_eq!(claimed, 2);
        assert_eq!(handler.delivered(), vec![a.id, b.id]);
        assert_eq!(datastore.completed(), vec![(b.id, Completion::Delivered)]);
    }

    #[tokio::test]
    async fn only_the_handlers_kinds_are_claimed() {
        let invite = message(OutboxKind::AdminInvite, 1);
        let other = message(OutboxKind::PublisherVerified, 1);
        let datastore = FakeDatastore::with(vec![invite.clone(), other]);
        let handler = ScriptedHandler::returning(vec![DeliveryResult::Delivered])
            .only(vec![OutboxKind::AdminInvite]);

        let claimed = service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap()
            .claimed;

        assert_eq!(claimed, 1);
        assert_eq!(datastore.claims(), vec![vec![OutboxKind::AdminInvite]]);
        assert_eq!(handler.delivered(), vec![invite.id]);
    }

    #[tokio::test]
    async fn a_handler_without_kinds_never_touches_the_datastore() {
        let datastore = FakeDatastore::with(vec![message(OutboxKind::AdminInvite, 1)]);
        let service = OutboxService::new(
            datastore.clone(),
            Serial(ScriptedHandler::returning(vec![]).only(vec![])),
            schedule(),
            5,
            TimeDelta::seconds(120),
        );

        assert_eq!(service.deliver_due(|| false).await.unwrap().claimed, 0);
        assert!(datastore.claims().is_empty());
    }

    /// Answers only the first message of each batch.
    #[derive(Clone)]
    struct FirstOnly;

    impl BatchDeliveryHandlerPort for FirstOnly {
        fn kinds(&self) -> Vec<OutboxKind> {
            vec![OutboxKind::NewsletterIssue]
        }

        async fn deliver_batch(&self, messages: &[ClaimedMessage]) -> Vec<DeliveryResult> {
            messages
                .iter()
                .take(1)
                .map(|_| DeliveryResult::Delivered)
                .collect()
        }
    }

    #[tokio::test]
    async fn a_message_the_handler_left_unanswered_is_retried_and_exhausted_ones_skip_it() {
        let exhausted = message(OutboxKind::NewsletterIssue, 11);
        let a = message(OutboxKind::NewsletterIssue, 1);
        let b = message(OutboxKind::NewsletterIssue, 1);
        let datastore = FakeDatastore::with(vec![exhausted.clone(), a.clone(), b.clone()]);
        let service = OutboxService::new(
            datastore.clone(),
            FirstOnly,
            schedule(),
            5,
            TimeDelta::seconds(120),
        );

        assert_eq!(service.deliver_due(|| false).await.unwrap().claimed, 3);

        let completed = datastore.completed();
        assert_eq!(
            completed[0],
            (exhausted.id, Completion::Dead("attempts exhausted".into()))
        );
        assert_eq!(completed[1], (a.id, Completion::Delivered));
        claims::assert_matches!(
            &completed[2],
            (id, Completion::RetryIn { error, .. }) if *id == b.id && error == NO_RESULT
        );
    }

    fn throttled(seconds: i64) -> DeliveryResult {
        DeliveryResult::Throttled {
            retry_after: TimeDelta::seconds(seconds),
        }
    }

    #[tokio::test]
    async fn on_the_bulk_lane_a_throttle_refunds_the_attempt_and_pauses_for_the_longest_wait() {
        let a = message(OutboxKind::NewsletterIssue, 10);
        let b = message(OutboxKind::NewsletterIssue, 1);
        let datastore = FakeDatastore::with(vec![a.clone(), b.clone()]);
        let handler = ScriptedHandler::returning(vec![throttled(30), throttled(90)]);
        let service = service(&datastore, &handler).refunding_throttles();

        let tick = service.deliver_due(|| false).await.unwrap();

        assert_eq!(tick.pause, Some(TimeDelta::seconds(90)));
        let completed = datastore.completed();
        // Even on its last attempt, a throttled message is not Dead: the attempt is given back.
        claims::assert_matches!(
            &completed[0].1,
            Completion::Throttled { delay, refund_window, .. }
                if *delay == TimeDelta::seconds(30) && *refund_window > TimeDelta::zero()
        );
        claims::assert_matches!(
            &completed[1].1,
            Completion::Throttled { delay, .. } if *delay == TimeDelta::seconds(90)
        );
    }

    #[tokio::test]
    async fn on_the_transactional_lane_a_throttle_counts_like_any_retryable_failure() {
        let a = message(OutboxKind::AdminInvite, 1);
        let last = message(OutboxKind::AdminInvite, 10);
        let datastore = FakeDatastore::with(vec![a.clone(), last.clone()]);
        let handler = ScriptedHandler::returning(vec![throttled(300), throttled(30)]);

        let tick = service(&datastore, &handler)
            .deliver_due(|| false)
            .await
            .unwrap();

        assert_eq!(tick.pause, None);
        let completed = datastore.completed();
        claims::assert_matches!(
            &completed[0].1,
            Completion::RetryIn { delay, error }
                if *delay == TimeDelta::seconds(300) && error == "throttled for 300 s"
        );
        assert_eq!(
            completed[1].1,
            Completion::Dead("retries exhausted: throttled for 30 s".into())
        );
    }

    #[tokio::test]
    async fn a_throttle_asking_past_the_backoff_cap_waits_the_cap() {
        let m = message(OutboxKind::NewsletterIssue, 1);
        let datastore = FakeDatastore::with(vec![m]);
        let handler = ScriptedHandler::returning(vec![throttled(86_400)]);

        let tick = service(&datastore, &handler)
            .refunding_throttles()
            .deliver_due(|| false)
            .await
            .unwrap();

        assert_eq!(tick.pause, Some(TimeDelta::hours(1)));
    }

    #[tokio::test]
    async fn a_stop_releases_every_message_not_yet_started() {
        let (a, b, c) = (
            message(OutboxKind::AdminInvite, 1),
            message(OutboxKind::AdminInvite, 1),
            message(OutboxKind::AdminInvite, 1),
        );
        let datastore = FakeDatastore::with(vec![a.clone(), b.clone(), c.clone()]);
        let handler = ScriptedHandler::returning(vec![DeliveryResult::Delivered]);

        // The stop arrives while the first message is being delivered.
        let started = handler.clone();
        service(&datastore, &handler)
            .deliver_due(move || !started.delivered().is_empty())
            .await
            .unwrap();

        assert_eq!(handler.delivered(), vec![a.id]);
        assert_eq!(
            datastore.completed(),
            vec![
                (a.id, Completion::Delivered),
                (b.id, Completion::Released),
                (c.id, Completion::Released),
            ]
        );
    }
}
