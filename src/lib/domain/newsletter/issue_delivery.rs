//! Decides, at send time, which Issue Emails of a claimed batch still go out, and sends those
//! in one call to the mailer.

use std::collections::HashMap;

use crate::domain::newsletter::entities::id::{IssueId, SubscriptionId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::issue_delivery_reads::{
    FoundSubscription, IssueDeliveryReadsPort,
};
use crate::domain::newsletter::ports::issue_mailer::{IssueBatchItem, IssueEmail, IssueMailerPort};
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::outbox::ports::delivery_handler::BatchDeliveryHandlerPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// What a message reports when the mailer answered fewer results than it was given.
pub const NO_MAILER_RESULT: &str = "mailer returned no result";

/// Delivers Issue Emails, a claimed batch at a time. One goes out only while:
///
/// - its Issue is not Cancelled (Discarded if it is);
/// - its Newsletter is still Published (Discarded if it was Unpublished, Suspended or Deleted);
/// - its Subscription is still Confirmed (Discarded if it ended since the Send).
///
/// An Issue or Subscription that no longer exists, or that never matched, is Dead: the fan-out
/// records neither, so it is a bug or a manual change worth looking at.
///
/// Each Issue in the batch, and its Newsletter, is read once, and the batch's Subscriptions are
/// read together. The reads are whatever `R` is: the relay wraps the datastore in a cache of
/// Issue and Newsletter state, whose TTL is how long a blast runs on after a Cancel or Unpublish.
/// The emails that pass go to the mailer in one [`IssueMailerPort::send_batch`], and each message
/// completes with its own result.
#[derive(Debug, Clone)]
pub struct IssueDelivery<R, T, M, C> {
    reads: R,
    tokens: T,
    mailer: M,
    codec: C,
}

/// An Issue that may still go out, with its Newsletter.
struct Deliverable {
    issue: Issue,
    newsletter: NewsletterSummary,
}

impl<R, T, M, C> IssueDelivery<R, T, M, C>
where
    R: IssueDeliveryReadsPort,
    T: UnsubscribeTokensPort,
    M: IssueMailerPort,
    C: NewsletterOutboxCodecPort,
{
    pub fn new(reads: R, tokens: T, mailer: M, codec: C) -> Self {
        Self {
            reads,
            tokens,
            mailer,
            codec,
        }
    }

    /// Whether `id`'s Issue Emails may go out, or how every one of them ends if not.
    async fn deliverable(&self, id: &IssueId) -> Result<Deliverable, DeliveryResult> {
        let issue = match self.reads.find_issue(id).await {
            Ok(Some(issue)) => issue,
            Ok(None) => return Err(DeliveryResult::Dead("issue not found".to_string())),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the issue");
                return Err(DeliveryResult::Retryable("issue lookup failed".to_string()));
            }
        };
        if issue.rendition().is_none() || issue.postal_address().is_none() {
            return Err(DeliveryResult::Dead(format!(
                "issue is {}",
                issue.status().as_str()
            )));
        }
        if issue.status() == IssueStatus::Cancelled {
            return Err(DeliveryResult::Discarded("issue cancelled".to_string()));
        }
        match self.reads.find_newsletter(issue.newsletter_id()).await {
            Ok(Some(newsletter))
                if newsletter.status == NewsletterStatus::Published && !newsletter.purged =>
            {
                Ok(Deliverable { issue, newsletter })
            }
            Ok(_) => Err(DeliveryResult::Discarded(
                "newsletter not published".to_string(),
            )),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the newsletter");
                Err(DeliveryResult::Retryable(
                    "newsletter lookup failed".to_string(),
                ))
            }
        }
    }
}

/// How one Subscription's copy of a deliverable Issue ends without being sent, if it does.
fn refusal(subscription: Option<&Subscription>, issue: &Issue) -> Option<DeliveryResult> {
    let Some(subscription) = subscription else {
        return Some(DeliveryResult::Dead("subscription not found".to_string()));
    };
    if subscription.newsletter_id() != issue.newsletter_id() {
        return Some(DeliveryResult::Dead(
            "subscription is to another newsletter".to_string(),
        ));
    }
    if subscription.status() != SubscriptionStatus::Confirmed {
        return Some(DeliveryResult::Discarded(format!(
            "subscription is {}",
            subscription.status().as_str()
        )));
    }
    None
}

impl<R, T, M, C> BatchDeliveryHandlerPort for IssueDelivery<R, T, M, C>
where
    R: IssueDeliveryReadsPort,
    T: UnsubscribeTokensPort,
    M: IssueMailerPort,
    C: NewsletterOutboxCodecPort,
{
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![OutboxKind::NewsletterIssue]
    }

    async fn deliver_batch(&self, messages: &[ClaimedMessage]) -> Vec<DeliveryResult> {
        let mut results: Vec<Option<DeliveryResult>> = vec![None; messages.len()];

        // Decode, and settle each Issue's fate once.
        let mut wanted: Vec<(usize, IssueId, SubscriptionId)> = Vec::new();
        for (index, message) in messages.iter().enumerate() {
            match self.codec.decode(message.kind, &message.payload) {
                Ok(NewsletterOutbox::IssueEmail {
                    issue_id,
                    subscription_id,
                }) => wanted.push((index, issue_id, subscription_id)),
                Ok(_) => results[index] = Some(DeliveryResult::Dead("not an issue email".into())),
                Err(error) => {
                    results[index] = Some(DeliveryResult::Dead(format!(
                        "undecodable payload: {error}"
                    )));
                }
            }
        }
        let mut issues: HashMap<IssueId, Result<Deliverable, DeliveryResult>> = HashMap::new();
        for (_, issue_id, _) in &wanted {
            if !issues.contains_key(issue_id) {
                let deliverable = self.deliverable(issue_id).await;
                issues.insert(*issue_id, deliverable);
            }
        }

        // Read the Subscriptions of the Issues that may still go out, together.
        let mut candidates: Vec<(usize, &Deliverable, SubscriptionId)> = Vec::new();
        for (index, issue_id, subscription_id) in &wanted {
            match &issues[issue_id] {
                Ok(deliverable) => candidates.push((*index, deliverable, *subscription_id)),
                Err(verdict) => results[*index] = Some(verdict.clone()),
            }
        }
        let ids: Vec<SubscriptionId> = candidates.iter().map(|(_, _, id)| *id).collect();
        let mut subscriptions: HashMap<SubscriptionId, Subscription> = HashMap::new();
        let mut invalid: HashMap<SubscriptionId, String> = HashMap::new();
        if !ids.is_empty() {
            match self.reads.find_subscriptions(&ids).await {
                Ok(found) => {
                    for entry in found {
                        match entry {
                            FoundSubscription::Valid(s) => {
                                subscriptions.insert(*s.id(), s);
                            }
                            FoundSubscription::Invalid { id, reason } => {
                                invalid.insert(id, reason);
                            }
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(error = %error, "could not look up the subscriptions");
                    for (index, _, _) in &candidates {
                        results[*index] = Some(DeliveryResult::Retryable(
                            "subscription lookup failed".to_string(),
                        ));
                    }
                    candidates.clear();
                }
            }
        }

        // Send what passes, in one call.
        let mut sending: Vec<(usize, &Deliverable, &Subscription)> = Vec::new();
        for (index, deliverable, subscription_id) in candidates {
            if let Some(reason) = invalid.get(&subscription_id) {
                results[index] = Some(DeliveryResult::Dead(reason.clone()));
                continue;
            }
            let subscription = subscriptions.get(&subscription_id);
            match (refusal(subscription, &deliverable.issue), subscription) {
                (Some(verdict), _) => results[index] = Some(verdict),
                (None, Some(subscription)) => sending.push((index, deliverable, subscription)),
                (None, None) => unreachable!("refusal answers a missing subscription"),
            }
        }
        let tokens: Vec<_> = sending
            .iter()
            .map(|(_, _, subscription)| self.tokens.issue(subscription.id()))
            .collect();
        let mut items = Vec::with_capacity(sending.len());
        for ((index, deliverable, subscription), token) in sending.iter().zip(&tokens) {
            let issue = &deliverable.issue;
            let (Some(rendition), Some(postal_address)) =
                (issue.rendition(), issue.postal_address())
            else {
                // `deliverable` checked both.
                results[*index] = Some(DeliveryResult::Dead("issue has no rendition".into()));
                continue;
            };
            items.push((
                *index,
                IssueBatchItem {
                    key: &messages[*index].id,
                    subscriber: subscription.subscriber(),
                    email: IssueEmail {
                        newsletter_id: &deliverable.newsletter.id,
                        newsletter_name: &deliverable.newsletter.name,
                        subject: issue.subject(),
                        rendition,
                        postal_address,
                        unsubscribe_token: token,
                    },
                },
            ));
        }
        if !items.is_empty() {
            let batch: Vec<IssueBatchItem<'_>> = items.iter().map(|(_, item)| *item).collect();
            let mut sent = self.mailer.send_batch(&batch).await.into_iter();
            for (index, _) in &items {
                results[*index] = Some(match sent.next() {
                    Some(Ok(())) => DeliveryResult::Delivered,
                    Some(Err(error)) => error.into(),
                    None => DeliveryResult::Retryable(NO_MAILER_RESULT.to_string()),
                });
            }
        }

        results
            .into_iter()
            .map(|result| {
                result.unwrap_or_else(|| DeliveryResult::Retryable(NO_MAILER_RESULT.into()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::IssueDelivery;
    use crate::domain::access::values::PostalAddress;
    use crate::domain::newsletter::entities::id::{IssueId, NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::issue::Issue;
    use crate::domain::newsletter::entities::newsletter::Stamp;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::outbox::NewsletterOutbox;
    use crate::domain::newsletter::ports::issue_delivery_reads::{
        FoundSubscription, IssueDeliveryReadsPort,
    };
    use crate::domain::newsletter::ports::issue_mailer::{
        IssueBatchItem, IssueEmail, IssueMailerPort,
    };
    use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
    use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
    use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::issue_body::IssueBody;
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::rendition::Rendition;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
    use crate::domain::outbox::ports::delivery_handler::BatchDeliveryHandlerPort;
    use crate::domain::outbox::values::claimed_message::ClaimedMessage;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::enums::{DeliveryResult, SendError};
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use crate::domain::shared::ids::AccountId;
    use chrono::Utc;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct World {
        issue: Option<Issue>,
        subscription: Option<Subscription>,
        /// More Subscriptions, for batches.
        others: Vec<Subscription>,
        issue_reads: usize,
        subscription_reads: usize,
        subscription_lookups_fail: bool,
        /// Subscriptions whose stored rows are corrupt.
        corrupt: Vec<SubscriptionId>,
        newsletter: Option<NewsletterSummary>,
        lookups_fail: bool,
    }

    #[derive(Clone)]
    struct Reads(Arc<Mutex<World>>);

    impl IssueDeliveryReadsPort for Reads {
        async fn find_issue(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
            let mut world = self.0.lock().unwrap();
            world.issue_reads += 1;
            if world.lookups_fail {
                return Err(anyhow::anyhow!("connection reset"));
            }
            Ok(world.issue.clone().filter(|i| i.id() == id))
        }

        async fn find_subscriptions(
            &self,
            ids: &[SubscriptionId],
        ) -> Result<Vec<FoundSubscription>, anyhow::Error> {
            let mut world = self.0.lock().unwrap();
            world.subscription_reads += 1;
            if world.subscription_lookups_fail {
                return Err(anyhow::anyhow!("connection reset"));
            }
            Ok(world
                .subscription
                .iter()
                .chain(&world.others)
                .filter(|s| ids.contains(s.id()))
                .cloned()
                .map(FoundSubscription::Valid)
                .chain(
                    world
                        .corrupt
                        .iter()
                        .filter(|id| ids.contains(id))
                        .map(|id| FoundSubscription::Invalid {
                            id: *id,
                            reason: "subscription is stored with an invalid email address".into(),
                        }),
                )
                .collect())
        }

        async fn find_newsletter(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
            let world = self.0.lock().unwrap();
            Ok(world.newsletter.clone().filter(|n| &n.id == id))
        }
    }

    #[derive(Clone)]
    struct Tokens;

    impl UnsubscribeTokensPort for Tokens {
        fn issue(&self, subscription_id: &SubscriptionId) -> UnsubscribeToken {
            UnsubscribeToken::from_parts(*subscription_id, "mac").unwrap()
        }

        fn verify(&self, _token: &UnsubscribeToken) -> bool {
            true
        }
    }

    /// What the mailer was asked to send: the key, the recipient, the subject, the address and
    /// the token.
    type Sent = (OutboxMessageId, String, String, String, String);

    #[derive(Clone, Default)]
    struct Mailer {
        sent: Arc<Mutex<Vec<Sent>>>,
        answer: Option<SendError>,
        /// Answers one result fewer than it was given.
        short: bool,
        batches: Arc<Mutex<usize>>,
    }

    impl IssueMailerPort for Mailer {
        async fn send_issue(
            &self,
            key: &OutboxMessageId,
            subscriber: &Subscriber,
            email: IssueEmail<'_>,
        ) -> Result<(), SendError> {
            self.sent.lock().unwrap().push((
                *key,
                subscriber.email().as_ref().to_string(),
                email.subject.as_ref().to_string(),
                email.postal_address.as_ref().to_string(),
                email.unsubscribe_token.as_str().to_string(),
            ));
            self.answer.clone().map_or(Ok(()), Err)
        }

        async fn send_batch(&self, items: &[IssueBatchItem<'_>]) -> Vec<Result<(), SendError>> {
            *self.batches.lock().unwrap() += 1;
            let mut results = Vec::new();
            for item in items {
                results.push(self.send_issue(item.key, item.subscriber, item.email).await);
            }
            if self.short {
                results.pop();
            }
            results
        }
    }

    /// Encodes only Issue Emails, as JSON of the two ids.
    #[derive(Clone)]
    struct Codec;

    impl NewsletterOutboxCodecPort for Codec {
        fn encode(&self, payload: &NewsletterOutbox) -> EncodedPayload {
            let NewsletterOutbox::IssueEmail {
                issue_id,
                subscription_id,
            } = payload
            else {
                unreachable!()
            };
            EncodedPayload {
                version: 1,
                json: format!("{} {}", issue_id.as_uuid(), subscription_id.as_uuid()),
            }
        }

        fn decode(
            &self,
            _kind: OutboxKind,
            payload: &EncodedPayload,
        ) -> Result<NewsletterOutbox, anyhow::Error> {
            let (issue, subscription) = payload
                .json
                .split_once(' ')
                .ok_or_else(|| anyhow::anyhow!("garbled"))?;
            Ok(NewsletterOutbox::IssueEmail {
                issue_id: IssueId::from(uuid::Uuid::parse_str(issue)?),
                subscription_id: SubscriptionId::from(uuid::Uuid::parse_str(subscription)?),
            })
        }
    }

    struct Fixture {
        world: Arc<Mutex<World>>,
        mailer: Mailer,
        handler: IssueDelivery<Reads, Tokens, Mailer, Codec>,
        message: ClaimedMessage,
        subscription_id: SubscriptionId,
    }

    fn fixture_with(mailer: Mailer) -> Fixture {
        let newsletter_id = NewsletterId::new();
        let mut issue = Issue::draft(
            newsletter_id,
            IssueSubject::new("This week").unwrap(),
            IssueBody::new("Hello").unwrap(),
            Stamp {
                at: Utc::now(),
                by: AccountId::new(),
            },
        );
        issue
            .begin_sending(
                Rendition::new("<p>Hello</p>".into(), "Hello".into()).unwrap(),
                PostalAddress::new("1 Main St, Nairobi").unwrap(),
                Stamp {
                    at: Utc::now(),
                    by: AccountId::new(),
                },
            )
            .unwrap();
        let subscription = Subscription::restore(
            SubscriptionId::new(),
            Subscriber::new(
                SubscriberName::new("Ada").unwrap(),
                EmailAddress::new("ada@example.com").unwrap(),
            ),
            newsletter_id,
            SubscriptionStatus::Confirmed,
            Utc::now(),
            Utc::now(),
            None,
        );
        let subscription_id = *subscription.id();
        let message = ClaimedMessage {
            id: OutboxMessageId::new(),
            claim_id: ClaimId::new(),
            seq: 1,
            kind: OutboxKind::NewsletterIssue,
            subject_id: subscription_id.as_uuid(),
            payload: Codec.encode(&NewsletterOutbox::IssueEmail {
                issue_id: *issue.id(),
                subscription_id,
            }),
            attempts: 1,
        };
        let world = Arc::new(Mutex::new(World {
            issue: Some(issue),
            subscription: Some(subscription),
            others: vec![],
            issue_reads: 0,
            subscription_reads: 0,
            subscription_lookups_fail: false,
            corrupt: vec![],
            newsletter: Some(NewsletterSummary {
                id: newsletter_id,
                name: NewsletterName::new("Weekly Rust").unwrap(),
                status: NewsletterStatus::Published,
                purged: false,
            }),
            lookups_fail: false,
        }));
        Fixture {
            handler: IssueDelivery::new(Reads(world.clone()), Tokens, mailer.clone(), Codec),
            world,
            mailer,
            message,
            subscription_id,
        }
    }

    fn fixture() -> Fixture {
        fixture_with(Mailer::default())
    }

    async fn deliver_one(f: &Fixture) -> DeliveryResult {
        let mut results = f
            .handler
            .deliver_batch(std::slice::from_ref(&f.message))
            .await;
        assert_eq!(results.len(), 1);
        results.pop().unwrap()
    }

    fn sent(f: &Fixture) -> Vec<Sent> {
        f.mailer.sent.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_confirmed_subscriber_gets_the_issue_with_their_token() {
        let f = fixture();

        let result = deliver_one(&f).await;

        assert_eq!(result, DeliveryResult::Delivered);
        assert_eq!(
            sent(&f),
            [(
                f.message.id,
                "ada@example.com".to_string(),
                "This week".to_string(),
                "1 Main St, Nairobi".to_string(),
                format!("{}.mac", f.subscription_id.as_uuid()),
            )]
        );
    }

    #[tokio::test]
    async fn a_cancelled_issue_is_discarded() {
        let f = fixture();
        f.world
            .lock()
            .unwrap()
            .issue
            .as_mut()
            .unwrap()
            .cancel(Stamp {
                at: Utc::now(),
                by: AccountId::new(),
            })
            .unwrap();

        let result = deliver_one(&f).await;

        assert_eq!(
            result,
            DeliveryResult::Discarded("issue cancelled".to_string())
        );
        assert!(sent(&f).is_empty());
    }

    #[tokio::test]
    async fn a_sent_issue_still_goes_out() {
        let f = fixture();
        f.world
            .lock()
            .unwrap()
            .issue
            .as_mut()
            .unwrap()
            .finish_sending()
            .unwrap();

        assert_eq!(deliver_one(&f).await, DeliveryResult::Delivered);
    }

    #[tokio::test]
    async fn an_ended_subscription_is_discarded() {
        for status in [
            SubscriptionStatus::Unsubscribed,
            SubscriptionStatus::Removed,
        ] {
            let f = fixture();
            {
                let mut world = f.world.lock().unwrap();
                let s = world.subscription.take().unwrap();
                world.subscription = Some(Subscription::restore(
                    *s.id(),
                    s.subscriber().clone(),
                    *s.newsletter_id(),
                    status,
                    Utc::now(),
                    Utc::now(),
                    Some(Utc::now()),
                ));
            }

            let result = deliver_one(&f).await;

            claims::assert_matches!(result, DeliveryResult::Discarded(_));
            assert!(sent(&f).is_empty());
        }
    }

    #[tokio::test]
    async fn an_unpublished_or_purged_newsletter_is_discarded() {
        for (status, purged) in [
            (NewsletterStatus::Unpublished, false),
            (NewsletterStatus::Deleted, false),
            (NewsletterStatus::Published, true),
        ] {
            let f = fixture();
            {
                let mut world = f.world.lock().unwrap();
                let newsletter = world.newsletter.as_mut().unwrap();
                newsletter.status = status;
                newsletter.purged = purged;
            }

            let result = deliver_one(&f).await;

            assert_eq!(
                result,
                DeliveryResult::Discarded("newsletter not published".to_string())
            );
        }
    }

    #[tokio::test]
    async fn a_missing_issue_or_subscription_is_dead() {
        let f = fixture();
        f.world.lock().unwrap().subscription = None;
        assert_eq!(
            deliver_one(&f).await,
            DeliveryResult::Dead("subscription not found".to_string())
        );

        let f = fixture();
        f.world.lock().unwrap().issue = None;
        assert_eq!(
            deliver_one(&f).await,
            DeliveryResult::Dead("issue not found".to_string())
        );
    }

    #[tokio::test]
    async fn a_failed_lookup_is_retried() {
        let f = fixture();
        f.world.lock().unwrap().lookups_fail = true;

        assert_eq!(
            deliver_one(&f).await,
            DeliveryResult::Retryable("issue lookup failed".to_string())
        );
    }

    #[tokio::test]
    async fn the_mailers_answer_is_the_result() {
        let f = fixture_with(Mailer {
            answer: Some(SendError::Retryable("429".to_string())),
            ..Mailer::default()
        });

        assert_eq!(
            deliver_one(&f).await,
            DeliveryResult::Retryable("429".to_string())
        );
    }

    #[tokio::test]
    async fn an_undecodable_payload_is_dead() {
        let f = fixture();
        let mut message = f.message.clone();
        message.payload.json = "garbage".to_string();

        let results = f.handler.deliver_batch(&[message]).await;

        claims::assert_matches!(results.as_slice(), [DeliveryResult::Dead(_)]);
    }

    /// Adds a Subscription to the fixture's Newsletter with `status`, and a message for it.
    fn another(f: &Fixture, email: &str, status: SubscriptionStatus) -> ClaimedMessage {
        let mut world = f.world.lock().unwrap();
        let issue = world.issue.as_ref().unwrap();
        let subscription = Subscription::restore(
            SubscriptionId::new(),
            Subscriber::new(
                SubscriberName::new("Reader").unwrap(),
                EmailAddress::new(email).unwrap(),
            ),
            *issue.newsletter_id(),
            status,
            Utc::now(),
            Utc::now(),
            None,
        );
        let message = ClaimedMessage {
            id: OutboxMessageId::new(),
            payload: Codec.encode(&NewsletterOutbox::IssueEmail {
                issue_id: *issue.id(),
                subscription_id: *subscription.id(),
            }),
            subject_id: subscription.id().as_uuid(),
            ..f.message.clone()
        };
        world.others.push(subscription);
        message
    }

    #[tokio::test]
    async fn a_batch_reads_once_sends_once_and_answers_each_message_in_order() {
        let f = fixture();
        let unsubscribed = another(&f, "gone@example.com", SubscriptionStatus::Unsubscribed);
        let grace = another(&f, "grace@example.com", SubscriptionStatus::Confirmed);
        let mut undecodable = f.message.clone();
        undecodable.id = OutboxMessageId::new();
        undecodable.payload.json = "garbage".to_string();
        let mut missing = f.message.clone();
        missing.id = OutboxMessageId::new();
        missing.payload = Codec.encode(&NewsletterOutbox::IssueEmail {
            issue_id: *f.world.lock().unwrap().issue.as_ref().unwrap().id(),
            subscription_id: SubscriptionId::new(),
        });
        let batch = [
            f.message.clone(),
            undecodable,
            missing,
            unsubscribed,
            grace.clone(),
        ];

        let results = f.handler.deliver_batch(&batch).await;

        assert_eq!(results.len(), 5);
        assert_eq!(results[0], DeliveryResult::Delivered);
        claims::assert_matches!(&results[1], DeliveryResult::Dead(r) if r.starts_with("undecodable"));
        assert_eq!(
            results[2],
            DeliveryResult::Dead("subscription not found".to_string())
        );
        assert_eq!(
            results[3],
            DeliveryResult::Discarded("subscription is unsubscribed".to_string())
        );
        assert_eq!(results[4], DeliveryResult::Delivered);
        let world = f.world.lock().unwrap();
        assert_eq!(world.issue_reads, 1, "the Issue is read once per batch");
        assert_eq!(
            world.subscription_reads, 1,
            "Subscriptions are read together"
        );
        assert_eq!(*f.mailer.batches.lock().unwrap(), 1);
        let keys: Vec<_> = sent(&f).into_iter().map(|s| s.0).collect();
        assert_eq!(keys, vec![f.message.id, grace.id]);
    }

    #[tokio::test]
    async fn a_failed_subscription_lookup_retries_only_what_it_held_up() {
        let f = fixture();
        f.world.lock().unwrap().subscription_lookups_fail = true;
        let mut undecodable = f.message.clone();
        undecodable.payload.json = "garbage".to_string();

        let results = f
            .handler
            .deliver_batch(&[f.message.clone(), undecodable])
            .await;

        assert_eq!(
            results[0],
            DeliveryResult::Retryable("subscription lookup failed".to_string())
        );
        claims::assert_matches!(&results[1], DeliveryResult::Dead(_));
        assert!(sent(&f).is_empty());
    }

    #[tokio::test]
    async fn a_batch_with_nothing_to_send_never_calls_the_mailer() {
        let f = fixture();
        f.world.lock().unwrap().newsletter.as_mut().unwrap().status = NewsletterStatus::Unpublished;
        let grace = another(&f, "grace@example.com", SubscriptionStatus::Confirmed);

        let results = f.handler.deliver_batch(&[f.message.clone(), grace]).await;

        assert!(
            results
                .iter()
                .all(|r| matches!(r, DeliveryResult::Discarded(_)))
        );
        assert_eq!(*f.mailer.batches.lock().unwrap(), 0);
        assert_eq!(f.world.lock().unwrap().subscription_reads, 0);
    }

    #[tokio::test]
    async fn a_result_the_mailer_left_out_is_retried() {
        let f = fixture_with(Mailer {
            short: true,
            ..Mailer::default()
        });
        let grace = another(&f, "grace@example.com", SubscriptionStatus::Confirmed);

        let results = f.handler.deliver_batch(&[f.message.clone(), grace]).await;

        assert_eq!(
            results,
            vec![
                DeliveryResult::Delivered,
                DeliveryResult::Retryable(super::NO_MAILER_RESULT.to_string())
            ]
        );
    }

    #[tokio::test]
    async fn a_corrupt_subscription_fails_only_its_own_email() {
        let f = fixture();
        let grace = another(&f, "grace@example.com", SubscriptionStatus::Confirmed);
        let corrupt = SubscriptionId::new();
        f.world.lock().unwrap().corrupt.push(corrupt);
        let mut bad = f.message.clone();
        bad.id = OutboxMessageId::new();
        bad.payload = Codec.encode(&NewsletterOutbox::IssueEmail {
            issue_id: *f.world.lock().unwrap().issue.as_ref().unwrap().id(),
            subscription_id: corrupt,
        });

        let results = f
            .handler
            .deliver_batch(&[f.message.clone(), bad, grace])
            .await;

        assert_eq!(
            results,
            vec![
                DeliveryResult::Delivered,
                DeliveryResult::Dead(
                    "subscription is stored with an invalid email address".to_string()
                ),
                DeliveryResult::Delivered,
            ]
        );
    }
}
