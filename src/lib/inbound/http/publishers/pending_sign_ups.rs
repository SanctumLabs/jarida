use std::num::NonZeroUsize;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Caps how many detached sign-ups and resends can be in flight at once.
///
/// The sign-up and resend handlers answer `202` at once and do their work in a spawned task, so
/// nothing else bounds how many of those tasks a flood of distinct addresses could start. Each
/// task holds one permit until it ends; a request that finds none free does no work and answers
/// the same `202`, so the cap cannot tell a caller anything about the address.
///
/// Sign-up and resend share one cap. [`ApiV1::scope`] registers it as app data, built once in
/// the composition root, so every worker shares the same permits.
///
/// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
#[derive(Debug, Clone)]
pub struct PendingSignUps {
    permits: Arc<Semaphore>,
    /// Kept for [`Self::wait_until_idle`] only.
    #[cfg(test)]
    capacity: NonZeroUsize,
}

impl PendingSignUps {
    /// A cap of `capacity` sign-ups and resends in flight.
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(capacity.get())),
            #[cfg(test)]
            capacity,
        }
    }

    /// A permit for one detached sign-up or resend, or `None` when `capacity` are in flight.
    /// Never waits: a request that waited for a permit would answer later than one that did not.
    pub(crate) fn try_start(&self) -> Option<OwnedSemaphorePermit> {
        self.permits.clone().try_acquire_owned().ok()
    }

    /// Waits until no sign-up or resend holds a permit.
    #[cfg(test)]
    pub(crate) async fn wait_until_idle(&self) {
        let capacity = u32::try_from(self.capacity.get()).expect("a test capacity fits in u32");
        let all = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.permits.acquire_many(capacity),
        )
        .await
        .expect("the detached service calls did not release their permits")
        .unwrap();
        drop(all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permit_is_refused_while_capacity_are_held_and_given_once_one_is_released() {
        let pending = PendingSignUps::new(NonZeroUsize::new(2).unwrap());

        let first = pending.try_start().expect("a free permit");
        let _second = pending.try_start().expect("a free permit");
        assert!(pending.try_start().is_none());

        drop(first);
        assert!(pending.try_start().is_some());
    }

    #[test]
    fn clones_share_the_permits() {
        let pending = PendingSignUps::new(NonZeroUsize::new(1).unwrap());
        let _held = pending.clone().try_start().expect("a free permit");

        assert!(pending.try_start().is_none());
    }
}
