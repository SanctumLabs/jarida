//! The fan-out worker: drives Sent Issues' fan-outs, recording their Issue Emails in the outbox.

use std::sync::Arc;
use std::time::Duration;

use crate::domain::newsletter::issue_fanout::IssueFanout;
use crate::domain::newsletter::ports::issue_fanout::{ChunkOutcome, IssueFanoutPort};

/// Aborts the task it holds when dropped.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Drives fan-outs until the task is aborted. Each claimed fan-out runs in its own task, so a
/// panic costs only that claim, which lapses with its lease. After a fan-out the next is claimed
/// at once; when none is waiting, or a claim fails, the worker waits `poll`.
///
/// Aborting it mid-chunk is safe: the chunk's transaction rolls back, and the next claim replays
/// it, recording nothing twice.
pub async fn run_issue_fanout<F: IssueFanoutPort>(fanout: IssueFanout<F>, poll: Duration) {
    let fanout = Arc::new(fanout);
    loop {
        // Aborted with this loop: a JoinHandle dropped on its own detaches its task, which would
        // go on recording chunks after the worker was stopped.
        let mut tick = AbortOnDrop({
            let fanout = Arc::clone(&fanout);
            tokio::spawn(async move { fanout.fan_out_next().await })
        });
        match (&mut tick.0).await {
            Ok(Ok(Some(outcome))) => {
                if outcome == ChunkOutcome::Lost {
                    tracing::warn!("an issue fan-out was taken over by another worker");
                }
                continue;
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => tracing::error!(error = ?error, "an issue fan-out failed"),
            Err(error) => tracing::error!(error = ?error, "an issue fan-out panicked"),
        }
        tokio::time::sleep(poll).await;
    }
}

#[cfg(test)]
mod tests {
    use super::run_issue_fanout;
    use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
    use crate::domain::newsletter::issue_fanout::IssueFanout;
    use crate::domain::newsletter::ports::issue_fanout::{
        ChunkOutcome, FanoutClaim, FanoutEvents, IssueFanoutPort,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Claims at once, then every chunk hangs until it is dropped, counting the drops.
    #[derive(Clone, Default)]
    struct Hanging {
        dropped: Arc<AtomicUsize>,
    }

    struct CountDrop(Arc<AtomicUsize>);

    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl IssueFanoutPort for Hanging {
        async fn claim(&self, _lease: Duration) -> Result<Option<FanoutClaim>, anyhow::Error> {
            Ok(Some(FanoutClaim {
                issue_id: IssueId::new(),
                newsletter_id: NewsletterId::new(),
                claim_id: uuid::Uuid::new_v4(),
            }))
        }

        async fn record_chunk(
            &self,
            _claim: &FanoutClaim,
            _chunk_size: u32,
            _lease: Duration,
            _events: &FanoutEvents,
        ) -> Result<ChunkOutcome, anyhow::Error> {
            let _guard = CountDrop(self.dropped.clone());
            std::future::pending::<()>().await;
            unreachable!()
        }
    }

    #[tokio::test]
    async fn stopping_the_worker_stops_the_chunk_in_hand() {
        let port = Hanging::default();
        let worker = tokio::spawn(run_issue_fanout(
            IssueFanout::new(port.clone(), 10, Duration::from_secs(60)),
            Duration::from_millis(10),
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;

        worker.abort();
        let _ = worker.await;
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(port.dropped.load(Ordering::SeqCst), 1);
    }
}
