//! The outbox relay: delivers due outbox messages on a poll until told to stop.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::domain::outbox::ports::delivery_handler::{
    BatchDeliveryHandlerPort, DeliveryHandlerPort, Serial,
};
use crate::domain::outbox::ports::outbox_datastore::OutboxDatastorePort;
use crate::domain::outbox::service::{OutboxService, Tick};
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// What a delivery that panicked reports, so its row is retried on the normal schedule (and ends
/// dead as "retries exhausted: handler panicked" once its attempts run out).
pub const HANDLER_PANICKED: &str = "handler panicked";

/// What a delivery that ran past its deadline reports; it is retried like a panic.
pub const HANDLER_TIMED_OUT: &str = "handler timed out";

/// Aborts the task it holds when dropped, so a tick never outlives the relay that started it.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs each delivery in its own task with a deadline, so a panic or a hang ends only that
/// message's delivery. A panic is logged and reported as [`DeliveryResult::Retryable`] with
/// [`HANDLER_PANICKED`]; a delivery still running at the deadline is aborted and reported with
/// [`HANDLER_TIMED_OUT`]. Either way the rest of the batch is delivered as usual. The deadline is
/// what bounds a tick, so the lease check at startup holds whatever a handler awaits (its
/// database reads as well as its send). The domain stays free of tokio; the relay requires this
/// wrapper.
#[derive(Debug, Clone)]
pub struct PanicIsolated<H> {
    handler: H,
    deadline: Duration,
}

impl<H: DeliveryHandlerPort> PanicIsolated<H> {
    pub fn new(handler: H, deadline: Duration) -> Self {
        Self { handler, deadline }
    }
}

impl<H: DeliveryHandlerPort> DeliveryHandlerPort for PanicIsolated<H> {
    fn kinds(&self) -> Vec<OutboxKind> {
        self.handler.kinds()
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        let handler = self.handler.clone();
        let owned = message.clone();
        let mut delivery = AbortOnDrop(tokio::spawn(async move { handler.deliver(&owned).await }));
        let Ok(joined) = tokio::time::timeout(self.deadline, &mut delivery.0).await else {
            // Dropping `delivery` aborts the task, so the hung delivery stops here.
            tracing::error!(
                message_id = %message.id.as_uuid(),
                kind = message.kind.as_str(),
                deadline_ms = u64::try_from(self.deadline.as_millis()).unwrap_or(u64::MAX),
                "an outbox delivery ran past its deadline; it will be retried"
            );
            return DeliveryResult::Retryable(HANDLER_TIMED_OUT.to_string());
        };
        match joined {
            Ok(result) => result,
            Err(error) => {
                // The panic's payload is not logged: it could quote a token or an address.
                tracing::error!(
                    message_id = %message.id.as_uuid(),
                    kind = message.kind.as_str(),
                    panicked = error.is_panic(),
                    "an outbox delivery panicked or was cancelled; it will be retried"
                );
                DeliveryResult::Retryable(HANDLER_PANICKED.to_string())
            }
        }
    }
}

/// Runs a whole batch in its own task with a deadline, for a handler that sends the batch at
/// once (the bulk lane). A panic or a batch still running at the deadline reports every message
/// in it as [`DeliveryResult::Retryable`], with [`HANDLER_PANICKED`] or [`HANDLER_TIMED_OUT`]; the
/// email service's per-message idempotency keys make resending the ones that did go out safe.
#[derive(Debug, Clone)]
pub struct PanicIsolatedBatch<B> {
    handler: B,
    deadline: Duration,
}

impl<B: BatchDeliveryHandlerPort> PanicIsolatedBatch<B> {
    pub fn new(handler: B, deadline: Duration) -> Self {
        Self { handler, deadline }
    }
}

impl<B: BatchDeliveryHandlerPort> BatchDeliveryHandlerPort for PanicIsolatedBatch<B> {
    fn kinds(&self) -> Vec<OutboxKind> {
        self.handler.kinds()
    }

    async fn deliver_batch(&self, messages: &[ClaimedMessage]) -> Vec<DeliveryResult> {
        let handler = self.handler.clone();
        let owned = messages.to_vec();
        let mut delivery = AbortOnDrop(tokio::spawn(
            async move { handler.deliver_batch(&owned).await },
        ));
        let failed =
            |reason: &str| vec![DeliveryResult::Retryable(reason.to_string()); messages.len()];
        let Ok(joined) = tokio::time::timeout(self.deadline, &mut delivery.0).await else {
            tracing::error!(
                messages = messages.len(),
                deadline_ms = u64::try_from(self.deadline.as_millis()).unwrap_or(u64::MAX),
                "an outbox batch ran past its deadline; every message in it will be retried"
            );
            return failed(HANDLER_TIMED_OUT);
        };
        match joined {
            Ok(results) => results,
            Err(error) => {
                tracing::error!(
                    messages = messages.len(),
                    panicked = error.is_panic(),
                    "an outbox batch panicked or was cancelled; every message in it will be retried"
                );
                failed(HANDLER_PANICKED)
            }
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A handler the relay may run: one whose deliveries are panic-isolated and bounded by a
/// deadline, so a tick never outlives the lease. Only [`Serial`] over [`PanicIsolated`] and
/// [`PanicIsolatedBatch`] are.
pub trait Isolated: BatchDeliveryHandlerPort + sealed::Sealed {}

impl<H: DeliveryHandlerPort> sealed::Sealed for Serial<PanicIsolated<H>> {}
impl<H: DeliveryHandlerPort> Isolated for Serial<PanicIsolated<H>> {}
impl<B: BatchDeliveryHandlerPort> sealed::Sealed for PanicIsolatedBatch<B> {}
impl<B: BatchDeliveryHandlerPort> Isolated for PanicIsolatedBatch<B> {}

/// Delivers due messages until `stop` says `true` (or its sender is dropped).
///
/// `lane` names the loop in its logs: each instance runs one per lane (transactional and bulk).
///
/// Each tick runs [`OutboxService::deliver_due`] in its own task, and the handler is
/// [`Isolated`], so a panic in a delivery costs only its messages one attempt; a panic
/// elsewhere in the tick is logged and the loop carries on, as it does after a failed tick. A
/// tick that a throttle ended pauses for the wait the email service asked for (only a lane that
/// refunds throttles reports one). A tick that claimed a full batch is
/// followed at once by the next; any other waits `poll` or until `stop`. A stop during a tick
/// lets the delivery in hand finish (one message on a [`Serial`] lane, the whole batch on the
/// bulk lane; the deadline bounds either) and releases what was not started, attempt and all.
///
/// A claim counts an attempt on every message in the batch before any is delivered, so a message
/// that crashes the process still runs out of attempts. The cost: when the process is killed
/// mid-tick (a crash, or a delivery in hand that outlasts the grace period), the batch's unsent
/// messages each lose one attempt without being tried, and wait out the lease before they are
/// claimed again.
pub async fn run_outbox_relay<D, H>(
    lane: &'static str,
    service: OutboxService<D, H>,
    poll: Duration,
    mut stop: watch::Receiver<bool>,
) where
    D: OutboxDatastorePort,
    H: Isolated,
{
    let batch_size = usize::try_from(service.batch_size()).unwrap_or(usize::MAX);
    // Shared so each tick's task can own a handle to it.
    let service = Arc::new(service);
    loop {
        if *stop.borrow() {
            return;
        }
        let mut tick = {
            let service = Arc::clone(&service);
            let stop = stop.clone();
            AbortOnDrop(tokio::spawn(async move {
                service.deliver_due(move || *stop.borrow()).await
            }))
        };
        let wait = match (&mut tick.0).await {
            Ok(Ok(Tick {
                pause: Some(pause), ..
            })) => {
                let pause = pause.to_std().unwrap_or_default();
                tracing::warn!(
                    lane,
                    pause_ms = u64::try_from(pause.as_millis()).unwrap_or(u64::MAX),
                    "the email service is throttling us; the lane pauses"
                );
                pause
            }
            Ok(Ok(Tick { claimed, .. })) if claimed > 0 && claimed >= batch_size => continue,
            Ok(Ok(_)) => poll,
            Ok(Err(error)) => {
                tracing::error!(lane, error = ?error, "the outbox relay's tick failed");
                poll
            }
            Err(error) => {
                tracing::error!(lane, error = ?error, "the outbox relay's tick panicked");
                poll
            }
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            changed = stop.changed() => {
                if changed.is_err() {
                    // Nobody can stop it any more, and nobody is waiting for it.
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::outbox::ports::outbox_datastore::CompleteError;
    use crate::domain::outbox::retry_schedule::RetrySchedule;
    use crate::domain::outbox::values::claimed_message::ClaimedMessage;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::enums::{Completion, DeliveryResult};
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use chrono::TimeDelta;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::task::JoinHandle;
    use uuid::Uuid;

    #[derive(Default)]
    struct FakeState {
        /// What each claim answers, in order; once empty, a claim finds nothing.
        claims: VecDeque<Result<usize, String>>,
        claim_calls: usize,
        completed: Vec<Completion>,
        /// The attempt count each claimed message carries; 0 means 1.
        attempts: u32,
    }

    #[derive(Clone, Default)]
    struct FakeDatastore(Arc<Mutex<FakeState>>);

    impl FakeDatastore {
        fn answering(claims: Vec<Result<usize, String>>) -> Self {
            let fake = Self::default();
            fake.0.lock().unwrap().claims = claims.into();
            fake
        }
        fn claim_calls(&self) -> usize {
            self.0.lock().unwrap().claim_calls
        }
        fn on_attempt(self, attempts: u32) -> Self {
            self.0.lock().unwrap().attempts = attempts;
            self
        }
        fn completed(&self) -> usize {
            self.0.lock().unwrap().completed.len()
        }
        fn completions(&self) -> Vec<Completion> {
            self.0.lock().unwrap().completed.clone()
        }
    }

    fn message(attempts: u32) -> ClaimedMessage {
        ClaimedMessage {
            id: OutboxMessageId::new(),
            claim_id: ClaimId::new(),
            seq: 1,
            kind: OutboxKind::ConfirmationRequest,
            subject_id: Uuid::new_v4(),
            attempts,
            payload: EncodedPayload {
                version: 1,
                json: "{}".into(),
            },
        }
    }

    impl OutboxDatastorePort for FakeDatastore {
        async fn claim_due(
            &self,
            _batch: u32,
            _lease: TimeDelta,
            _kinds: &[OutboxKind],
        ) -> Result<Vec<ClaimedMessage>, anyhow::Error> {
            let mut state = self.0.lock().unwrap();
            state.claim_calls += 1;
            let attempts = state.attempts.max(1);
            match state.claims.pop_front() {
                Some(Ok(n)) => Ok((0..n).map(|_| message(attempts)).collect()),
                Some(Err(e)) => Err(anyhow::anyhow!(e)),
                None => Ok(vec![]),
            }
        }

        async fn complete(
            &self,
            _id: &OutboxMessageId,
            _claim: &ClaimId,
            completion: &Completion,
        ) -> Result<(), CompleteError> {
            self.0.lock().unwrap().completed.push(completion.clone());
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

    #[derive(Clone, Copy)]
    enum Behaviour {
        Deliver,
        /// Panics on the first call only.
        PanicOnce,
        /// Takes this long to deliver.
        Slow(Duration),
        /// The email service asks for this many seconds' wait.
        Throttle(i64),
    }

    #[derive(Clone)]
    struct FakeHandler {
        behaviour: Behaviour,
        calls: Arc<AtomicUsize>,
        finished: Arc<AtomicUsize>,
    }

    impl FakeHandler {
        fn new(behaviour: Behaviour) -> Self {
            Self {
                behaviour,
                calls: Arc::default(),
                finished: Arc::default(),
            }
        }
    }

    impl DeliveryHandlerPort for FakeHandler {
        fn kinds(&self) -> Vec<OutboxKind> {
            OutboxKind::ALL.to_vec()
        }

        async fn deliver(&self, _message: &ClaimedMessage) -> DeliveryResult {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            match self.behaviour {
                Behaviour::PanicOnce if call == 0 => panic!("the handler broke"),
                Behaviour::Slow(took) => tokio::time::sleep(took).await,
                Behaviour::Throttle(seconds) => {
                    return DeliveryResult::Throttled {
                        retry_after: TimeDelta::seconds(seconds),
                    };
                }
                _ => {}
            }
            self.finished.fetch_add(1, Ordering::SeqCst);
            DeliveryResult::Delivered
        }
    }

    const POLL: Duration = Duration::from_secs(60);
    const DEADLINE: Duration = Duration::from_secs(20);

    fn start(
        datastore: &FakeDatastore,
        handler: &FakeHandler,
        batch_size: u32,
    ) -> (JoinHandle<()>, watch::Sender<bool>) {
        start_lane(datastore, handler, batch_size, false)
    }

    fn start_lane(
        datastore: &FakeDatastore,
        handler: &FakeHandler,
        batch_size: u32,
        refunding: bool,
    ) -> (JoinHandle<()>, watch::Sender<bool>) {
        let schedule = RetrySchedule::new(
            TimeDelta::seconds(10),
            TimeDelta::hours(1),
            10,
            TimeDelta::seconds(120),
            TimeDelta::hours(24),
        )
        .unwrap();
        let service = OutboxService::new(
            datastore.clone(),
            Serial(PanicIsolated::new(handler.clone(), DEADLINE)),
            schedule,
            batch_size,
            TimeDelta::seconds(120),
        );
        let service = if refunding {
            service.refunding_throttles()
        } else {
            service
        };
        let (stop, stopped) = watch::channel(false);
        (
            tokio::spawn(run_outbox_relay("test", service, POLL, stopped)),
            stop,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn relay_survives_a_panicking_delivery() {
        let datastore = FakeDatastore::answering(vec![Ok(1), Ok(1)]);
        let handler = FakeHandler::new(Behaviour::PanicOnce);
        let (relay, stop) = start(&datastore, &handler, 5);

        // The first tick panics; the second, one poll later, delivers.
        tokio::time::sleep(POLL + Duration::from_secs(1)).await;

        assert_eq!(handler.calls.load(Ordering::SeqCst), 2);
        assert_eq!(handler.finished.load(Ordering::SeqCst), 1);
        assert!(!relay.is_finished(), "the relay ended after a panic");
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_delivery_strands_none_of_its_batch() {
        let datastore = FakeDatastore::answering(vec![Ok(3)]);
        let handler = FakeHandler::new(Behaviour::PanicOnce);
        let (relay, stop) = start(&datastore, &handler, 5);

        // Far less than one poll: everything below happened in the first tick.
        tokio::time::sleep(Duration::from_millis(10)).await;

        assert_eq!(handler.calls.load(Ordering::SeqCst), 3);
        assert_eq!(handler.finished.load(Ordering::SeqCst), 2);
        let completions = datastore.completions();
        assert_eq!(completions.len(), 3);
        match &completions[0] {
            Completion::RetryIn { delay, error } => {
                assert_eq!(error, HANDLER_PANICKED);
                assert!(*delay >= TimeDelta::seconds(8) && *delay <= TimeDelta::seconds(12));
            }
            other => panic!("expected the panicking message to be retried, got {other:?}"),
        }
        assert_eq!(
            completions[1..],
            [Completion::Delivered, Completion::Delivered]
        );
        assert_eq!(datastore.claim_calls(), 1);
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivery_that_panics_on_its_last_attempt_ends_dead() {
        let datastore = FakeDatastore::answering(vec![Ok(1)]).on_attempt(10);
        let handler = FakeHandler::new(Behaviour::PanicOnce);
        let (relay, stop) = start(&datastore, &handler, 5);

        tokio::time::sleep(Duration::from_millis(10)).await;

        assert_eq!(
            datastore.completions(),
            vec![Completion::Dead(format!(
                "retries exhausted: {HANDLER_PANICKED}"
            ))]
        );
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivery_past_its_deadline_is_aborted_and_retried() {
        let datastore = FakeDatastore::answering(vec![Ok(2)]);
        let handler = FakeHandler::new(Behaviour::Slow(DEADLINE * 10));
        let (relay, stop) = start(&datastore, &handler, 5);

        // Both deliveries hang; each is cut off at the deadline, so the tick ends after two.
        tokio::time::sleep(DEADLINE * 2 + Duration::from_secs(1)).await;

        assert_eq!(handler.calls.load(Ordering::SeqCst), 2);
        let completions = datastore.completions();
        assert_eq!(
            completions.len(),
            2,
            "the tick did not end at the deadlines"
        );
        for completion in &completions {
            match completion {
                Completion::RetryIn { error, .. } => assert_eq!(error, HANDLER_TIMED_OUT),
                other => panic!("expected a timed-out delivery to be retried, got {other:?}"),
            }
        }

        // Stop returns promptly, and the aborted deliveries never finish.
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), relay)
            .await
            .expect("the relay did not stop")
            .unwrap();
        tokio::time::sleep(DEADLINE * 10).await;
        assert_eq!(
            handler.finished.load(Ordering::SeqCst),
            0,
            "a timed-out delivery ran on"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn relay_survives_a_failed_tick() {
        let datastore = FakeDatastore::answering(vec![Err("database unreachable".into()), Ok(1)]);
        let handler = FakeHandler::new(Behaviour::Deliver);
        let (relay, stop) = start(&datastore, &handler, 5);

        tokio::time::sleep(POLL + Duration::from_secs(1)).await;

        assert_eq!(datastore.claim_calls(), 2);
        assert_eq!(handler.finished.load(Ordering::SeqCst), 1);
        assert!(!relay.is_finished(), "the relay ended after a failed tick");
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_batch_starts_the_next_tick_at_once() {
        let datastore = FakeDatastore::answering(vec![Ok(2), Ok(2), Ok(1)]);
        let handler = FakeHandler::new(Behaviour::Deliver);
        let (relay, stop) = start(&datastore, &handler, 2);

        // Far less than one poll: two full batches ran back to back, and the partial third
        // batch ended the run, so the relay now waits.
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(datastore.claim_calls(), 3);
        assert_eq!(handler.finished.load(Ordering::SeqCst), 5);

        tokio::time::sleep(POLL).await;
        assert_eq!(datastore.claim_calls(), 4, "a partial batch waits one poll");
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_empty_tick_waits_for_the_poll_even_with_a_batch_of_one() {
        let datastore = FakeDatastore::answering(vec![]);
        let handler = FakeHandler::new(Behaviour::Deliver);
        let (relay, stop) = start(&datastore, &handler, 1);

        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(datastore.claim_calls(), 1);
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn stop_ends_the_relay_after_the_tick_in_hand() {
        let datastore = FakeDatastore::answering(vec![Ok(1)]);
        let handler = FakeHandler::new(Behaviour::Slow(Duration::from_secs(5)));
        let (mut relay, stop) = start(&datastore, &handler, 5);

        // The delivery is under way when stop arrives.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(handler.calls.load(Ordering::SeqCst), 1);
        stop.send(true).unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!relay.is_finished(), "stop cut the tick short");

        tokio::time::timeout(Duration::from_secs(10), &mut relay)
            .await
            .expect("the relay did not stop")
            .unwrap();
        assert_eq!(handler.finished.load(Ordering::SeqCst), 1);
        assert_eq!(datastore.completed(), 1, "the tick in hand was completed");
        assert_eq!(datastore.claim_calls(), 1, "no tick started after stop");
    }

    #[tokio::test(start_paused = true)]
    async fn stop_releases_the_messages_the_tick_has_not_started() {
        let datastore = FakeDatastore::answering(vec![Ok(5)]);
        let handler = FakeHandler::new(Behaviour::Slow(Duration::from_secs(5)));
        let (relay, stop) = start(&datastore, &handler, 5);

        tokio::time::sleep(Duration::from_secs(1)).await;
        stop.send(true).unwrap();
        // One delivery's time, not five.
        tokio::time::timeout(Duration::from_secs(5), relay)
            .await
            .expect("the relay did not stop after the message in hand")
            .unwrap();

        assert_eq!(handler.calls.load(Ordering::SeqCst), 1);
        let mut expected = vec![Completion::Released; 5];
        expected[0] = Completion::Delivered;
        assert_eq!(datastore.completions(), expected);
        assert_eq!(datastore.claim_calls(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn aborting_the_relay_mid_tick_aborts_the_delivery() {
        let datastore = FakeDatastore::answering(vec![Ok(1)]);
        let handler = FakeHandler::new(Behaviour::Slow(Duration::from_secs(5)));
        let (relay, _stop) = start(&datastore, &handler, 5);

        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(handler.calls.load(Ordering::SeqCst), 1);
        relay.abort();
        let _ = relay.await;

        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(
            handler.finished.load(Ordering::SeqCst),
            0,
            "the delivery ran on"
        );
        assert_eq!(datastore.completed(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttled_lane_claims_nothing_until_the_wait_is_over() {
        // Even a full batch waits: the throttle wins over draining the queue.
        let datastore = FakeDatastore::answering(vec![Ok(2), Ok(2)]);
        let handler = FakeHandler::new(Behaviour::Throttle(600));
        let (relay, stop) = start_lane(&datastore, &handler, 2, true);

        tokio::time::sleep(POLL * 2).await;
        assert_eq!(
            datastore.claim_calls(),
            1,
            "the lane claimed during the pause"
        );

        tokio::time::sleep(Duration::from_secs(600) - POLL * 2 + Duration::from_secs(1)).await;
        assert_eq!(datastore.claim_calls(), 2);
        stop.send(true).unwrap();
        relay.await.unwrap();
    }

    /// A batch handler that panics, or hangs, on every batch.
    #[derive(Clone)]
    struct BrokenBatch(Behaviour);

    impl BatchDeliveryHandlerPort for BrokenBatch {
        fn kinds(&self) -> Vec<OutboxKind> {
            vec![OutboxKind::NewsletterIssue]
        }

        async fn deliver_batch(&self, messages: &[ClaimedMessage]) -> Vec<DeliveryResult> {
            match self.0 {
                Behaviour::Slow(took) => tokio::time::sleep(took).await,
                _ => panic!("the batch broke"),
            }
            vec![DeliveryResult::Delivered; messages.len()]
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_that_panics_or_hangs_retries_every_message_in_it() {
        let messages = vec![message(1), message(1), message(1)];
        for (behaviour, reason) in [
            (Behaviour::PanicOnce, HANDLER_PANICKED),
            (Behaviour::Slow(DEADLINE * 10), HANDLER_TIMED_OUT),
        ] {
            let isolated = PanicIsolatedBatch::new(BrokenBatch(behaviour), DEADLINE);

            let results = isolated.deliver_batch(&messages).await;

            assert_eq!(
                results,
                vec![DeliveryResult::Retryable(reason.to_string()); 3]
            );
        }
    }
}
