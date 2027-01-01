/*!
The purge of Permanently Deleted Newsletters: once a Newsletter's Restore Window has passed, it is
purged and its Subscriptions are Closed, a chunk at a time. A worker drives it with
[NewsletterPurge::purge_next]. A claim of the Newsletter's name or Slug still purges it at once
(see [NewsletterDatastorePort::insert]) if that comes first.

[NewsletterDatastorePort::insert]: crate::domain::newsletter::ports::newsletter_datastore::NewsletterDatastorePort::insert
*/

use crate::domain::audit::Actor;
use crate::domain::newsletter::ports::newsletter_purge::{NewsletterPurgePort, PurgeStep};
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use chrono::{DateTime, Utc};
use std::num::NonZeroU32;

/// The Actor of the Audit Events the purge stores.
pub const PURGE_ACTOR: Actor = Actor::System {
    process: "newsletter_purge",
};

#[derive(Debug, Clone)]
pub struct NewsletterPurge<P: NewsletterPurgePort> {
    newsletters: P,
    restore_window: RestoreWindow,
    chunk_size: NonZeroU32,
}

impl<P: NewsletterPurgePort> NewsletterPurge<P> {
    pub fn new(newsletters: P, restore_window: RestoreWindow, chunk_size: NonZeroU32) -> Self {
        Self {
            newsletters,
            restore_window,
            chunk_size,
        }
    }

    /// Purges the next Newsletter that is Permanently Deleted at `now`, or Closes more
    /// Subscriptions of one purged before. `None` when nothing is left to do.
    ///
    /// # Errors
    ///
    /// A failed step. It wrote nothing, and the steps before it stand, so the next call goes on
    /// from there.
    pub async fn purge_next(&self, now: DateTime<Utc>) -> Result<Option<PurgeStep>, anyhow::Error> {
        self.newsletters
            .purge_next(
                &PURGE_ACTOR,
                self.restore_window.purgeable_before(&now),
                self.chunk_size,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::{NewsletterPurge, PURGE_ACTOR};
    use crate::domain::audit::Actor;
    use crate::domain::newsletter::ports::newsletter_purge::{NewsletterPurgePort, PurgeStep};
    use crate::domain::newsletter::values::restore_window::RestoreWindow;
    use chrono::{DateTime, TimeDelta, Utc};
    use std::num::NonZeroU32;
    use std::sync::{Arc, Mutex};

    type Call = (Actor, DateTime<Utc>, NonZeroU32);

    #[derive(Clone, Default)]
    struct Recording(Arc<Mutex<Vec<Call>>>);

    impl NewsletterPurgePort for Recording {
        async fn purge_next(
            &self,
            actor: &Actor,
            purgeable_before: DateTime<Utc>,
            chunk_size: NonZeroU32,
        ) -> Result<Option<PurgeStep>, anyhow::Error> {
            self.0
                .lock()
                .unwrap()
                .push((actor.clone(), purgeable_before, chunk_size));
            Ok(None)
        }
    }

    #[tokio::test]
    async fn only_newsletters_past_their_restore_window_are_purged_by_the_system() {
        let port = Recording::default();
        let chunk_size = NonZeroU32::new(10).unwrap();
        let purge = NewsletterPurge::new(
            port.clone(),
            RestoreWindow::from_days(30).unwrap(),
            chunk_size,
        );
        let now = Utc::now();

        assert!(purge.purge_next(now).await.unwrap().is_none());

        assert_eq!(
            *port.0.lock().unwrap(),
            [(PURGE_ACTOR, now - TimeDelta::days(30), chunk_size)]
        );
    }
}
