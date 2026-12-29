//! Sends a batch of Issue Emails as concurrent single sends, until the email service has a batch
//! endpoint.

use futures_util::StreamExt;

use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::issue_mailer::{IssueBatchItem, IssueEmail, IssueMailerPort};
use crate::domain::outbox::values::enums::SendError;
use crate::domain::outbox::values::ids::OutboxMessageId;

/// Wraps a mailer so a batch goes out as single sends with at most `concurrency` in flight. Each
/// send keeps its own idempotency key and its own result, so one refused address fails only
/// itself. When the email service gains a batch endpoint, its adapter overrides
/// [`IssueMailerPort::send_batch`] and this wrapper goes.
#[derive(Debug, Clone)]
pub struct ConcurrentIssueMailer<M> {
    mailer: M,
    concurrency: usize,
}

impl<M: IssueMailerPort> ConcurrentIssueMailer<M> {
    /// `concurrency` below 1 is taken as 1.
    pub fn new(mailer: M, concurrency: usize) -> Self {
        Self {
            mailer,
            concurrency: concurrency.max(1),
        }
    }
}

impl<M: IssueMailerPort> IssueMailerPort for ConcurrentIssueMailer<M> {
    async fn send_issue(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        email: IssueEmail<'_>,
    ) -> Result<(), SendError> {
        self.mailer.send_issue(key, subscriber, email).await
    }

    async fn send_batch(&self, items: &[IssueBatchItem<'_>]) -> Vec<Result<(), SendError>> {
        // Built before streaming, so no closure has to be general over the items' lifetimes.
        let sends: Vec<_> = items
            .iter()
            .map(|item| {
                self.mailer
                    .send_issue(item.key, item.subscriber, item.email)
            })
            .collect();
        futures_util::stream::iter(sends)
            .buffered(self.concurrency)
            .collect()
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::access::values::PostalAddress;
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::rendition::Rendition;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Takes a second per send, refuses the addresses starting with "bad", and records the most
    /// sends it saw in flight at once.
    #[derive(Clone, Default)]
    struct Slow {
        in_flight: Arc<AtomicUsize>,
        most: Arc<AtomicUsize>,
    }

    impl IssueMailerPort for Slow {
        async fn send_issue(
            &self,
            _key: &OutboxMessageId,
            subscriber: &Subscriber,
            _email: IssueEmail<'_>,
        ) -> Result<(), SendError> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            if subscriber.email().as_ref().starts_with("bad") {
                Err(SendError::Rejected("422".into()))
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_goes_out_concurrently_with_a_result_per_item_in_order() {
        let slow = Slow::default();
        let mailer = ConcurrentIssueMailer::new(slow.clone(), 4);
        let newsletter_id = NewsletterId::new();
        let name = NewsletterName::new("Weekly Rust").unwrap();
        let subject = IssueSubject::new("This week").unwrap();
        let rendition = Rendition::new("<p>Hi</p>".into(), "Hi".into()).unwrap();
        let address = PostalAddress::new("1 Main St, Nairobi").unwrap();
        let token = UnsubscribeToken::from_parts(SubscriptionId::new(), "mac").unwrap();
        let email = IssueEmail {
            newsletter_id: &newsletter_id,
            newsletter_name: &name,
            subject: &subject,
            rendition: &rendition,
            postal_address: &address,
            unsubscribe_token: &token,
        };
        let people: Vec<(OutboxMessageId, Subscriber)> = (0..10)
            .map(|n| {
                let local = if n == 3 {
                    "bad".to_string()
                } else {
                    format!("r{n}")
                };
                (
                    OutboxMessageId::new(),
                    Subscriber::new(
                        SubscriberName::new("R").unwrap(),
                        EmailAddress::new(&format!("{local}@example.com")).unwrap(),
                    ),
                )
            })
            .collect();
        let items: Vec<IssueBatchItem<'_>> = people
            .iter()
            .map(|(key, subscriber)| IssueBatchItem {
                key,
                subscriber,
                email,
            })
            .collect();

        let started = tokio::time::Instant::now();
        let results = mailer.send_batch(&items).await;

        assert_eq!(results.len(), 10);
        assert_eq!(results[3], Err(SendError::Rejected("422".into())));
        assert!(results.iter().enumerate().all(|(n, r)| n == 3 || r.is_ok()));
        assert_eq!(slow.most.load(Ordering::SeqCst), 4);
        assert!(
            started.elapsed() <= Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }
}
