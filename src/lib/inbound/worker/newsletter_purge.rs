//! The purge worker: purges Permanently Deleted Newsletters on a timer, Closing their
//! Subscriptions.

use crate::domain::newsletter::newsletter_purge::NewsletterPurge;
use crate::domain::newsletter::ports::newsletter_purge::NewsletterPurgePort;
use chrono::Utc;
use std::time::Duration;

/// Purges at once and then `every` so often, until it is dropped. Each run takes steps until
/// nothing is left to do. A failed step ends its run, and the next run goes on from there.
///
/// Dropping it mid-step is safe: the step's transaction rolls back. Several workers can run at
/// once, because each step skips the Newsletters another has locked.
pub async fn run_newsletter_purge<P: NewsletterPurgePort>(
    purge: NewsletterPurge<P>,
    every: Duration,
) {
    let mut every = tokio::time::interval(every);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        every.tick().await;
        loop {
            match purge.purge_next(Utc::now()).await {
                Ok(Some(step)) => tracing::info!(
                    newsletter_id = %step.newsletter_id.as_uuid(),
                    purged = step.purged,
                    closed_subscriptions = step.closed_subscriptions,
                    "purged a permanently deleted newsletter"
                ),
                Ok(None) => break,
                Err(error) => {
                    tracing::error!(error = ?error, "could not purge a permanently deleted newsletter");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::run_newsletter_purge;
    use crate::domain::audit::Actor;
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::newsletter_purge::NewsletterPurge;
    use crate::domain::newsletter::ports::newsletter_purge::{NewsletterPurgePort, PurgeStep};
    use crate::domain::newsletter::values::restore_window::RestoreWindow;
    use chrono::{DateTime, Utc};
    use std::num::NonZeroU32;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Takes a step, fails, and then takes one more step before nothing is left.
    #[derive(Clone, Default)]
    struct FailsOnce(Arc<AtomicUsize>);

    impl NewsletterPurgePort for FailsOnce {
        async fn purge_next(
            &self,
            _actor: &Actor,
            _purgeable_before: DateTime<Utc>,
            _chunk_size: NonZeroU32,
        ) -> Result<Option<PurgeStep>, anyhow::Error> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                1 => anyhow::bail!("connection refused"),
                0 | 2 => Ok(Some(PurgeStep {
                    newsletter_id: NewsletterId::new(),
                    purged: true,
                    closed_subscriptions: 1,
                })),
                _ => Ok(None),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_drains_the_work_and_a_failure_waits_for_the_next_run() {
        let port = FailsOnce::default();
        let worker = tokio::spawn(run_newsletter_purge(
            NewsletterPurge::new(
                port.clone(),
                RestoreWindow::from_days(30).unwrap(),
                NonZeroU32::new(10).unwrap(),
            ),
            Duration::from_secs(60),
        ));

        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(port.0.load(Ordering::SeqCst), 2, "a step, then the failure");

        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            port.0.load(Ordering::SeqCst),
            4,
            "a step, then nothing left"
        );
        assert!(!worker.is_finished());
        worker.abort();
    }
}
