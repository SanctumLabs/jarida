//! Checks the outbox on a timer and warns in the log when it needs a person, so a deployment that
//! scrapes no metrics can still alert.

use std::time::Duration;

use crate::domain::outbox::alerts::{AlertThresholds, Breach};
use crate::domain::outbox::ports::outbox_stats::OutboxStatsPort;

/// Checks the outbox at once and then `every` so often, until it is dropped. Each figure past its
/// threshold is a warning at every check, so the warnings stop when the problem does. A failed
/// read is a warning too, and so is one still running when the next check is due (a lock on the
/// table, say); it is dropped, and the next check tries again.
pub async fn run_outbox_monitor<O: OutboxStatsPort>(
    outbox: O,
    thresholds: AlertThresholds,
    every: Duration,
) {
    let deadline = every;
    let mut every = tokio::time::interval(every);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        every.tick().await;
        let checked = tokio::time::timeout(deadline, check(&outbox, &thresholds))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the check did not finish in time")));
        match checked {
            Ok(breaches) => {
                for breach in breaches {
                    tracing::warn!(
                        lane = breach.lane,
                        concern = breach.concern.as_str(),
                        value = breach.value,
                        threshold = breach.threshold,
                        "the outbox needs attention"
                    );
                }
            }
            Err(error) => tracing::warn!(error = ?error, "could not check the outbox"),
        }
    }
}

async fn check<O: OutboxStatsPort>(
    outbox: &O,
    thresholds: &AlertThresholds,
) -> Result<Vec<Breach>, anyhow::Error> {
    Ok(thresholds.breaches(&outbox.stats().await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::outbox::values::outbox_stats::OutboxStats;
    use chrono::TimeDelta;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Fails its first read, never answers its second, and answers every later one.
    #[derive(Clone, Default)]
    struct FailsThenHangs(Arc<AtomicUsize>);

    impl OutboxStatsPort for FailsThenHangs {
        async fn stats(&self) -> Result<OutboxStats, anyhow::Error> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => anyhow::bail!("connection refused"),
                1 => std::future::pending().await,
                _ => Ok(OutboxStats::default()),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_or_hung_check_does_not_stop_the_monitor() {
        let outbox = FailsThenHangs::default();
        let monitor = tokio::spawn(run_outbox_monitor(
            outbox.clone(),
            AlertThresholds {
                oldest_due: TimeDelta::seconds(1),
                transactional_oldest_pending: TimeDelta::seconds(1),
                dead_per_hour: 1,
            },
            Duration::from_secs(60),
        ));

        tokio::time::sleep(Duration::from_secs(210)).await;

        assert_eq!(outbox.0.load(Ordering::SeqCst), 4);
        assert!(!monitor.is_finished());
        monitor.abort();
    }
}
