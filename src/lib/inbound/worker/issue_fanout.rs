//! The fan-out worker: drives Sent Issues' fan-outs, recording their Issue Emails in the outbox.

use std::sync::Arc;
use std::time::Duration;

use crate::domain::newsletter::issue_fanout::IssueFanout;
use crate::domain::newsletter::ports::issue_fanout::{ChunkOutcome, IssueFanoutPort};

/// Drives fan-outs until the task is aborted. Each claimed fan-out runs in its own task, so a
/// panic costs only that claim, which lapses with its lease. After a fan-out the next is claimed
/// at once; when none is waiting, or a claim fails, the worker waits `poll`.
///
/// Aborting it mid-chunk is safe: the chunk's transaction rolls back, and the next claim replays
/// it, recording nothing twice.
pub async fn run_issue_fanout<F: IssueFanoutPort>(fanout: IssueFanout<F>, poll: Duration) {
    let fanout = Arc::new(fanout);
    loop {
        let tick = {
            let fanout = Arc::clone(&fanout);
            tokio::spawn(async move { fanout.fan_out_next().await })
        };
        match tick.await {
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
