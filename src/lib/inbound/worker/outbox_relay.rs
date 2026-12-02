//! The outbox relay: delivers due outbox messages on a poll until told to stop.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::ports::outbox_datastore::OutboxDatastorePort;
use crate::domain::outbox::service::OutboxService;
use crate::domain::outbox::values::{ClaimedMessage, DeliveryResult, OutboxKind};

/// What a delivery that panicked reports, so its row is retried on the normal schedule (and ends
/// dead as "retries exhausted: handler panicked" once its attempts run out).
pub const HANDLER_PANICKED: &str = "handler panicked";

/// Aborts the task it holds when dropped, so a tick never outlives the relay that started it.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs each delivery in its own task, so a panic ends only that message's delivery: it is logged
/// and reported as [`DeliveryResult::Retryable`] with [`HANDLER_PANICKED`], and the rest of the
/// batch is delivered as usual. The domain stays free of tokio; the relay requires this wrapper.
#[derive(Debug, Clone)]
pub struct PanicIsolated<H>(H);

impl<H: DeliveryHandlerPort> PanicIsolated<H> {
    pub fn new(handler: H) -> Self {
        Self(handler)
    }
}

impl<H: DeliveryHandlerPort> DeliveryHandlerPort for PanicIsolated<H> {
    fn kinds(&self) -> Vec<OutboxKind> {
        self.0.kinds()
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        let handler = self.0.clone();
        let owned = message.clone();
        let mut delivery = AbortOnDrop(tokio::spawn(async move { handler.deliver(&owned).await }));
        match (&mut delivery.0).await {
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

/// Delivers due messages until `stop` says `true` (or its sender is dropped).
///
/// Each tick runs [`OutboxService::deliver_due`] in its own task, and the handler is
/// [`PanicIsolated`], so a panic in one delivery costs only that message one attempt; a panic
/// elsewhere in the tick is logged and the loop carries on, as it does after a failed tick. A tick that claimed a full batch is
/// followed at once by the next; any other waits `poll` or until `stop`. A stop during a tick
/// lets that tick finish first.
pub async fn run_outbox_relay<D, H>(
    service: OutboxService<D, PanicIsolated<H>>,
    poll: Duration,
    mut stop: watch::Receiver<bool>,
) where
    D: OutboxDatastorePort,
    H: DeliveryHandlerPort,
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
            AbortOnDrop(tokio::spawn(async move { service.deliver_due().await }))
        };
        let full_batch = match (&mut tick.0).await {
            Ok(Ok(claimed)) => claimed > 0 && claimed >= batch_size,
            Ok(Err(error)) => {
                tracing::error!(error = ?error, "the outbox relay's tick failed");
                false
            }
            Err(error) => {
                tracing::error!(error = ?error, "the outbox relay's tick panicked");
                false
            }
        };
        if full_batch {
            continue;
        }
        tokio::select! {
            () = tokio::time::sleep(poll) => {}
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
    use crate::domain::outbox::values::{
        ClaimId, ClaimedMessage, Completion, DeliveryResult, EncodedPayload, OutboxKind,
        OutboxMessageId,
    };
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
                _ => {}
            }
            self.finished.fetch_add(1, Ordering::SeqCst);
            DeliveryResult::Delivered
        }
    }

    const POLL: Duration = Duration::from_secs(60);

    fn start(
        datastore: &FakeDatastore,
        handler: &FakeHandler,
        batch_size: u32,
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
            PanicIsolated::new(handler.clone()),
            schedule,
            batch_size,
            TimeDelta::seconds(120),
        );
        let (stop, stopped) = watch::channel(false);
        (tokio::spawn(run_outbox_relay(service, POLL, stopped)), stop)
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
}
