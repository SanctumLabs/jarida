//! Decides, at send time, whether an Issue Email still goes out.

use crate::domain::newsletter::entities::id::{IssueId, SubscriptionId};
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::issue_delivery_reads::IssueDeliveryReadsPort;
use crate::domain::newsletter::ports::issue_mailer::{IssueEmail, IssueMailerPort};
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

/// Delivers Issue Emails. One goes out only while:
///
/// - its Issue is not Cancelled (Discarded if it is);
/// - its Subscription is still Confirmed (Discarded if it ended since the Send);
/// - its Newsletter is still Published (Discarded if it was Unpublished, Suspended or Deleted).
///
/// An Issue or Subscription that no longer exists, or that never matched, is Dead: the fan-out
/// records neither, so it is a bug or a manual change worth looking at.
#[derive(Debug, Clone)]
pub struct IssueDelivery<R, T, M, C> {
    reads: R,
    tokens: T,
    mailer: M,
    codec: C,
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

    async fn deliver_issue_email(
        &self,
        message: &ClaimedMessage,
        issue_id: &IssueId,
        subscription_id: &SubscriptionId,
    ) -> DeliveryResult {
        let issue = match self.reads.find_issue(issue_id).await {
            Ok(Some(issue)) => issue,
            Ok(None) => return DeliveryResult::Dead("issue not found".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the issue");
                return DeliveryResult::Retryable("issue lookup failed".to_string());
            }
        };
        let (Some(rendition), Some(postal_address)) = (issue.rendition(), issue.postal_address())
        else {
            return DeliveryResult::Dead(format!("issue is {}", issue.status().as_str()));
        };
        if issue.status() == IssueStatus::Cancelled {
            return DeliveryResult::Discarded("issue cancelled".to_string());
        }
        let subscription = match self.reads.find_subscription(subscription_id).await {
            Ok(Some(subscription)) => subscription,
            Ok(None) => return DeliveryResult::Dead("subscription not found".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the subscription");
                return DeliveryResult::Retryable("subscription lookup failed".to_string());
            }
        };
        if subscription.newsletter_id() != issue.newsletter_id() {
            return DeliveryResult::Dead("subscription is to another newsletter".to_string());
        }
        if subscription.status() != SubscriptionStatus::Confirmed {
            return DeliveryResult::Discarded(format!(
                "subscription is {}",
                subscription.status().as_str()
            ));
        }
        let newsletter = match self.reads.find_newsletter(issue.newsletter_id()).await {
            Ok(Some(newsletter))
                if newsletter.status == NewsletterStatus::Published && !newsletter.purged =>
            {
                newsletter
            }
            Ok(_) => return DeliveryResult::Discarded("newsletter not published".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the newsletter");
                return DeliveryResult::Retryable("newsletter lookup failed".to_string());
            }
        };
        let token = self.tokens.issue(subscription.id());
        let email = IssueEmail {
            newsletter_id: &newsletter.id,
            newsletter_name: &newsletter.name,
            subject: issue.subject(),
            rendition,
            postal_address,
            unsubscribe_token: &token,
        };
        match self
            .mailer
            .send_issue(&message.id, subscription.subscriber(), email)
            .await
        {
            Ok(()) => DeliveryResult::Delivered,
            Err(error) => error.into(),
        }
    }
}

impl<R, T, M, C> DeliveryHandlerPort for IssueDelivery<R, T, M, C>
where
    R: IssueDeliveryReadsPort,
    T: UnsubscribeTokensPort,
    M: IssueMailerPort,
    C: NewsletterOutboxCodecPort,
{
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![OutboxKind::NewsletterIssue]
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        match self.codec.decode(message.kind, &message.payload) {
            Ok(NewsletterOutbox::IssueEmail {
                issue_id,
                subscription_id,
            }) => {
                self.deliver_issue_email(message, &issue_id, &subscription_id)
                    .await
            }
            Ok(_) => DeliveryResult::Dead("not an issue email".to_string()),
            Err(error) => DeliveryResult::Dead(format!("undecodable payload: {error}")),
        }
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
    use crate::domain::newsletter::ports::issue_delivery_reads::IssueDeliveryReadsPort;
    use crate::domain::newsletter::ports::issue_mailer::{IssueEmail, IssueMailerPort};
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
    use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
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
        newsletter: Option<NewsletterSummary>,
        lookups_fail: bool,
    }

    #[derive(Clone)]
    struct Reads(Arc<Mutex<World>>);

    impl IssueDeliveryReadsPort for Reads {
        async fn find_issue(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
            let world = self.0.lock().unwrap();
            if world.lookups_fail {
                return Err(anyhow::anyhow!("connection reset"));
            }
            Ok(world.issue.clone().filter(|i| i.id() == id))
        }

        async fn find_subscription(
            &self,
            id: &SubscriptionId,
        ) -> Result<Option<Subscription>, anyhow::Error> {
            let world = self.0.lock().unwrap();
            Ok(world.subscription.clone().filter(|s| s.id() == id))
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

    fn sent(f: &Fixture) -> Vec<Sent> {
        f.mailer.sent.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_confirmed_subscriber_gets_the_issue_with_their_token() {
        let f = fixture();

        let result = f.handler.deliver(&f.message).await;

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

        let result = f.handler.deliver(&f.message).await;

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

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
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

            let result = f.handler.deliver(&f.message).await;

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

            let result = f.handler.deliver(&f.message).await;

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
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("subscription not found".to_string())
        );

        let f = fixture();
        f.world.lock().unwrap().issue = None;
        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("issue not found".to_string())
        );
    }

    #[tokio::test]
    async fn a_failed_lookup_is_retried() {
        let f = fixture();
        f.world.lock().unwrap().lookups_fail = true;

        assert_eq!(
            f.handler.deliver(&f.message).await,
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
            f.handler.deliver(&f.message).await,
            DeliveryResult::Retryable("429".to_string())
        );
    }

    #[tokio::test]
    async fn an_undecodable_payload_is_dead() {
        let f = fixture();
        let mut message = f.message.clone();
        message.payload.json = "garbage".to_string();

        claims::assert_matches!(f.handler.deliver(&message).await, DeliveryResult::Dead(_));
    }
}
