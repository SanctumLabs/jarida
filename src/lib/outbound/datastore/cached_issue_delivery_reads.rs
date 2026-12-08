//! A short-lived cache of the Issue and Newsletter state that delivering Issue Emails reads.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use crate::domain::newsletter::entities::id::{IssueId, NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::ports::issue_delivery_reads::{
    FoundSubscription, IssueDeliveryReadsPort,
};
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;

/// Remembers each Issue and Newsletter it reads for `ttl`, so a blast reads them once per `ttl`
/// per instance instead of once per batch. A Sending Issue's content cannot change, so the only
/// cost is that a Cancel or an Unpublish reaches the bulk lane up to `ttl` late: that is the
/// kill switch's latency. Only state that lets an email go out is remembered (an Issue that is
/// not Cancelled, a Published Newsletter that is not purged), so a Newsletter republished right
/// after an Unpublish resumes at once rather than being discarded for a further `ttl`.
/// Subscriptions are never cached; a lookup that fails or finds nothing is not remembered.
#[derive(Debug, Clone)]
pub struct CachedIssueDeliveryReads<R> {
    reads: R,
    ttl: Duration,
    issues: Arc<Mutex<Entries<IssueId, Issue>>>,
    newsletters: Arc<Mutex<Entries<NewsletterId, NewsletterSummary>>>,
}

#[derive(Debug)]
struct Entries<K, V>(HashMap<K, (Instant, V)>);

impl<K: Eq + Hash, V: Clone> Entries<K, V> {
    fn get(&self, key: &K, now: Instant) -> Option<V> {
        self.0
            .get(key)
            .filter(|(expires, _)| *expires > now)
            .map(|(_, value)| value.clone())
    }

    fn put(&mut self, key: K, value: V, now: Instant, ttl: Duration) {
        self.0.retain(|_, (expires, _)| *expires > now);
        self.0.insert(key, (now + ttl, value));
    }
}

impl<K, V> Default for Entries<K, V> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<R: IssueDeliveryReadsPort> CachedIssueDeliveryReads<R> {
    pub fn new(reads: R, ttl: Duration) -> Self {
        Self {
            reads,
            ttl,
            issues: Arc::default(),
            newsletters: Arc::default(),
        }
    }
}

impl<R: IssueDeliveryReadsPort> IssueDeliveryReadsPort for CachedIssueDeliveryReads<R> {
    async fn find_issue(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
        if let Some(issue) = lock(&self.issues).get(id, Instant::now()) {
            return Ok(Some(issue));
        }
        let found = self.reads.find_issue(id).await?;
        if let Some(issue) = found
            .as_ref()
            .filter(|i| i.status() != IssueStatus::Cancelled)
        {
            lock(&self.issues).put(*id, issue.clone(), Instant::now(), self.ttl);
        }
        Ok(found)
    }

    async fn find_subscriptions(
        &self,
        ids: &[SubscriptionId],
    ) -> Result<Vec<FoundSubscription>, anyhow::Error> {
        self.reads.find_subscriptions(ids).await
    }

    async fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
        if let Some(newsletter) = lock(&self.newsletters).get(id, Instant::now()) {
            return Ok(Some(newsletter));
        }
        let found = self.reads.find_newsletter(id).await?;
        if let Some(newsletter) = found
            .as_ref()
            .filter(|n| n.status == NewsletterStatus::Published && !n.purged)
        {
            lock(&self.newsletters).put(*id, newsletter.clone(), Instant::now(), self.ttl);
        }
        Ok(found)
    }
}

/// A poisoned lock only means another delivery panicked mid-insert; the map is still sound.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct Counting {
        newsletter_reads: Arc<AtomicUsize>,
        status: Arc<Mutex<Option<NewsletterStatus>>>,
    }

    impl IssueDeliveryReadsPort for Counting {
        async fn find_issue(&self, _id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
            Ok(None)
        }

        async fn find_subscriptions(
            &self,
            _ids: &[SubscriptionId],
        ) -> Result<Vec<FoundSubscription>, anyhow::Error> {
            Ok(vec![])
        }

        async fn find_newsletter(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
            self.newsletter_reads.fetch_add(1, Ordering::SeqCst);
            Ok(
                (*self.status.lock().unwrap()).map(|status| NewsletterSummary {
                    id: *id,
                    name: NewsletterName::new("Weekly Rust").unwrap(),
                    status,
                    purged: false,
                }),
            )
        }
    }

    const TTL: Duration = Duration::from_secs(30);

    #[tokio::test(start_paused = true)]
    async fn an_unpublished_newsletter_is_not_remembered_so_a_republish_resumes_at_once() {
        let inner = Counting::default();
        *inner.status.lock().unwrap() = Some(NewsletterStatus::Unpublished);
        let cached = CachedIssueDeliveryReads::new(inner.clone(), TTL);
        let id = NewsletterId::new();

        let unpublished = cached.find_newsletter(&id).await.unwrap().unwrap();
        *inner.status.lock().unwrap() = Some(NewsletterStatus::Published);
        let republished = cached.find_newsletter(&id).await.unwrap().unwrap();

        assert_eq!(unpublished.status, NewsletterStatus::Unpublished);
        assert_eq!(republished.status, NewsletterStatus::Published);
    }

    #[tokio::test(start_paused = true)]
    async fn a_newsletter_is_read_once_per_ttl_and_a_change_shows_after_it() {
        let inner = Counting::default();
        *inner.status.lock().unwrap() = Some(NewsletterStatus::Published);
        let cached = CachedIssueDeliveryReads::new(inner.clone(), TTL);
        let id = NewsletterId::new();

        let first = cached.find_newsletter(&id).await.unwrap().unwrap();
        *inner.status.lock().unwrap() = Some(NewsletterStatus::Unpublished);
        tokio::time::advance(TTL - Duration::from_secs(1)).await;
        let within = cached.find_newsletter(&id).await.unwrap().unwrap();
        tokio::time::advance(Duration::from_secs(2)).await;
        let after = cached.find_newsletter(&id).await.unwrap().unwrap();

        assert_eq!(first.status, NewsletterStatus::Published);
        assert_eq!(within.status, NewsletterStatus::Published);
        assert_eq!(after.status, NewsletterStatus::Unpublished);
        assert_eq!(inner.newsletter_reads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_found_is_not_remembered() {
        let inner = Counting::default();
        let cached = CachedIssueDeliveryReads::new(inner.clone(), TTL);
        let id = NewsletterId::new();

        assert!(cached.find_newsletter(&id).await.unwrap().is_none());
        assert!(cached.find_newsletter(&id).await.unwrap().is_none());

        assert_eq!(inner.newsletter_reads.load(Ordering::SeqCst), 2);
    }
}
