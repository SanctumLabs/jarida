//! The outbox relay: delivers due outbox messages on a poll until told to stop.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::ports::outbox_datastore::OutboxDatastorePort;
use crate::domain::outbox::service::OutboxService;

/// Aborts the task it holds when dropped, so a tick never outlives the relay that started it.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Delivers due messages until `stop` says `true` (or its sender is dropped).
///
/// Each tick runs [`OutboxService::deliver_due`] in its own task, so a panic in a delivery is
/// logged and the loop carries on, as does a failed tick. A tick that claimed a full batch is
/// followed at once by the next; any other waits `poll` or until `stop`. A stop during a tick
/// lets that tick finish first.
pub async fn run_outbox_relay<D, H>(
    service: OutboxService<D, H>,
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
        completed: usize,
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
        fn completed(&self) -> usize {
            self.0.lock().unwrap().completed
        }
    }

    fn message() -> ClaimedMessage {
        ClaimedMessage {
            id: OutboxMessageId::new(),
            claim_id: ClaimId::new(),
            seq: 1,
            kind: OutboxKind::ConfirmationRequest,
            subject_id: Uuid::new_v4(),
            attempts: 1,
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
            match state.claims.pop_front() {
                Some(Ok(n)) => Ok((0..n).map(|_| message()).collect()),
                Some(Err(e)) => Err(anyhow::anyhow!(e)),
                None => Ok(vec![]),
            }
        }

        async fn complete(
            &self,
            _id: &OutboxMessageId,
            _claim: &ClaimId,
            _completion: &Completion,
        ) -> Result<(), CompleteError> {
            self.0.lock().unwrap().completed += 1;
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
            handler.clone(),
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
