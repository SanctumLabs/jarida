//! Decides, at send time, whether a Confirmation Request still goes out.

use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use chrono::Utc;

/// Delivers the newsletter context's outbox messages: a Confirmation Request goes out only while
/// its Subscription is still Pending and current and its Newsletter still exists.
#[derive(Debug, Clone)]
pub struct NewsletterDelivery<D, M, C> {
    datastore: D,
    mailer: M,
    codec: C,
    window: ConfirmationWindow,
}

impl<D, M, C> NewsletterDelivery<D, M, C>
where
    D: SubscriptionDatastorePort,
    M: ConfirmationMailerPort,
    C: NewsletterOutboxCodecPort,
{
    pub fn new(datastore: D, mailer: M, codec: C, window: ConfirmationWindow) -> Self {
        Self {
            datastore,
            mailer,
            codec,
            window,
        }
    }

    async fn deliver_confirmation_request(
        &self,
        message: &ClaimedMessage,
        subscription_id: &SubscriptionId,
        token: &ConfirmationToken,
    ) -> DeliveryResult {
        let subscription = match self.datastore.find_subscription(subscription_id).await {
            Ok(Some(subscription)) => subscription,
            Ok(None) => return DeliveryResult::Dead("subscription not found".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the subscription");
                return DeliveryResult::Retryable("subscription lookup failed".to_string());
            }
        };
        if subscription.status() != SubscriptionStatus::Pending {
            return DeliveryResult::Discarded(format!(
                "subscription is {}",
                subscription.status().as_str()
            ));
        }
        if !subscription.is_current(&Utc::now(), &self.window) {
            return DeliveryResult::Discarded("subscription expired".to_string());
        }
        let newsletter = match self
            .datastore
            .find_newsletter(subscription.newsletter_id())
            .await
        {
            Ok(Some(newsletter))
                if newsletter.status != NewsletterStatus::Deleted && !newsletter.purged =>
            {
                newsletter
            }
            Ok(_) => return DeliveryResult::Discarded("newsletter deleted".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the newsletter");
                return DeliveryResult::Retryable("newsletter lookup failed".to_string());
            }
        };
        match self
            .mailer
            .send_confirmation_request(
                &message.id,
                subscription.subscriber(),
                &newsletter.name,
                token,
            )
            .await
        {
            Ok(()) => DeliveryResult::Delivered,
            Err(error) => error.into(),
        }
    }
}

impl<D, M, C> DeliveryHandlerPort for NewsletterDelivery<D, M, C>
where
    D: SubscriptionDatastorePort,
    M: ConfirmationMailerPort,
    C: NewsletterOutboxCodecPort,
{
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![OutboxKind::ConfirmationRequest]
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        let payload = match self.codec.decode(message.kind, &message.payload) {
            Ok(payload) => payload,
            Err(error) => {
                return DeliveryResult::Dead(format!("undecodable payload: {error}"));
            }
        };
        match payload {
            NewsletterOutbox::ConfirmationRequest {
                subscription_id,
                token,
            } => {
                self.deliver_confirmation_request(message, &subscription_id, &token)
                    .await
            }
            // Issue Emails are routed to the IssueDelivery handler by kind, so none arrives here.
            NewsletterOutbox::IssueEmail { .. } => {
                DeliveryResult::Dead("an issue email reached the confirmation handler".to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NewsletterDelivery;
    use crate::domain::audit::AuditEvent;
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::outbox::NewsletterOutbox;
    use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
    use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
    use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
    use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
    use crate::domain::newsletter::ports::subscription_datastore::{
        EndOutcome, NewsletterSummary, SubscriptionDatastorePort,
    };
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
    use crate::domain::outbox::values::claimed_message::ClaimedMessage;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::enums::{DeliveryResult, SendError};
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use crate::domain::outbox::values::outbox_message::OutboxMessage;
    use chrono::{DateTime, TimeDelta, Utc};
    use std::sync::{Arc, Mutex};

    /// A datastore holding one Subscription and one Newsletter. Only the lookups the handler
    /// makes are implemented.
    #[derive(Clone, Default)]
    struct FakeDatastore {
        subscription: Arc<Mutex<Option<Subscription>>>,
        newsletter: Arc<Mutex<Option<NewsletterSummary>>>,
        subscription_lookup_fails: Arc<Mutex<bool>>,
        newsletter_lookup_fails: Arc<Mutex<bool>>,
    }

    impl SubscriptionDatastorePort for FakeDatastore {
        async fn find_subscription(
            &self,
            id: &SubscriptionId,
        ) -> Result<Option<Subscription>, anyhow::Error> {
            if *self.subscription_lookup_fails.lock().unwrap() {
                return Err(anyhow::anyhow!("connection reset by peer"));
            }
            Ok(self
                .subscription
                .lock()
                .unwrap()
                .clone()
                .filter(|s| s.id() == id))
        }

        async fn find_newsletter(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<NewsletterSummary>, anyhow::Error> {
            if *self.newsletter_lookup_fails.lock().unwrap() {
                return Err(anyhow::anyhow!("connection reset by peer"));
            }
            Ok(self
                .newsletter
                .lock()
                .unwrap()
                .clone()
                .filter(|n| &n.id == id))
        }

        async fn find_subscriber(
            &self,
            _: &EmailAddress,
        ) -> Result<Option<Subscriber>, SubscribeError> {
            unimplemented!()
        }
        async fn find_latest_subscription(
            &self,
            _: &Subscriber,
            _: &NewsletterId,
        ) -> Result<Option<Subscription>, SubscribeError> {
            unimplemented!()
        }
        async fn find_confirmation_requests(
            &self,
            _: &Subscriber,
        ) -> Result<Vec<DateTime<Utc>>, SubscribeError> {
            unimplemented!()
        }
        async fn insert_subscription(
            &self,
            _: &Subscription,
            _: &ConfirmationToken,
            _: Option<&SubscriptionId>,
            _: usize,
            _: &AuditEvent,
            _: &OutboxMessage<NewsletterOutbox>,
        ) -> Result<(), SubscribeError> {
            unimplemented!()
        }
        async fn renew_confirmation_request(
            &self,
            _: &Subscription,
            _: &ConfirmationToken,
            _: usize,
            _: &AuditEvent,
            _: &OutboxMessage<NewsletterOutbox>,
        ) -> Result<(), SubscribeError> {
            unimplemented!()
        }
        async fn find_subscription_by_token(
            &self,
            _: &ConfirmationToken,
        ) -> Result<Option<Subscription>, ConfirmError> {
            unimplemented!()
        }
        async fn update_subscription_status(
            &self,
            _: &Subscription,
            _: &AuditEvent,
        ) -> Result<(), ConfirmError> {
            unimplemented!()
        }
        async fn find_latest_subscription_by_email(
            &self,
            _: &NewsletterId,
            _: &EmailAddress,
        ) -> Result<Option<Subscription>, anyhow::Error> {
            unimplemented!()
        }
        async fn end_subscription(
            &self,
            _: &Subscription,
            _: &AuditEvent,
        ) -> Result<EndOutcome, anyhow::Error> {
            unimplemented!()
        }
    }

    type Sent = (OutboxMessageId, ConfirmationToken);

    /// Records every send; answers `outcome`.
    #[derive(Clone, Default)]
    struct RecordingMailer {
        sent: Arc<Mutex<Vec<Sent>>>,
        outcome: Arc<Mutex<Option<SendError>>>,
    }

    impl ConfirmationMailerPort for RecordingMailer {
        async fn send_confirmation_request(
            &self,
            key: &OutboxMessageId,
            _: &Subscriber,
            _: &NewsletterName,
            token: &ConfirmationToken,
        ) -> Result<(), SendError> {
            self.sent.lock().unwrap().push((*key, token.clone()));
            match self.outcome.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    /// Decodes to a fixed payload, or fails.
    #[derive(Clone)]
    struct FakeCodec(Option<NewsletterOutbox>);

    impl NewsletterOutboxCodecPort for FakeCodec {
        fn encode(&self, _: &NewsletterOutbox) -> EncodedPayload {
            EncodedPayload {
                version: 1,
                json: String::new(),
            }
        }

        fn decode(
            &self,
            _: OutboxKind,
            _: &EncodedPayload,
        ) -> Result<NewsletterOutbox, anyhow::Error> {
            self.0.clone().ok_or_else(|| anyhow::anyhow!("bad json"))
        }
    }

    struct Fixture {
        datastore: FakeDatastore,
        mailer: RecordingMailer,
        token: ConfirmationToken,
        message: ClaimedMessage,
        handler: NewsletterDelivery<FakeDatastore, RecordingMailer, FakeCodec>,
    }

    fn window() -> ConfirmationWindow {
        ConfirmationWindow::from_hours(24).unwrap()
    }

    fn fixture_with(
        status: SubscriptionStatus,
        requested_ago: TimeDelta,
        newsletter_status: Option<NewsletterStatus>,
        purged: bool,
    ) -> Fixture {
        let newsletter_id = NewsletterId::new();
        let subscription_id = SubscriptionId::new();
        let token = ConfirmationToken::generate();
        let requested_at = Utc::now() - requested_ago;
        let subscription = Subscription::restore(
            subscription_id,
            Subscriber::new(
                SubscriberName::new("le guin").unwrap(),
                EmailAddress::new("ursula@example.com").unwrap(),
            ),
            newsletter_id,
            status,
            requested_at,
            requested_at,
            status.is_ended().then_some(requested_at),
        );
        let datastore = FakeDatastore::default();
        *datastore.subscription.lock().unwrap() = Some(subscription);
        *datastore.newsletter.lock().unwrap() = newsletter_status.map(|status| NewsletterSummary {
            id: newsletter_id,
            name: NewsletterName::new("Earthsea").unwrap(),
            status,
            purged,
        });
        let mailer = RecordingMailer::default();
        let codec = FakeCodec(Some(NewsletterOutbox::ConfirmationRequest {
            subscription_id,
            token: token.clone(),
        }));
        Fixture {
            handler: NewsletterDelivery::new(datastore.clone(), mailer.clone(), codec, window()),
            datastore,
            mailer,
            token,
            message: ClaimedMessage {
                id: OutboxMessageId::new(),
                claim_id: ClaimId::new(),
                seq: 1,
                kind: OutboxKind::ConfirmationRequest,
                subject_id: subscription_id.as_uuid(),
                attempts: 1,
                payload: EncodedPayload {
                    version: 1,
                    json: String::new(),
                },
            },
        }
    }

    fn fixture(status: SubscriptionStatus, newsletter: NewsletterStatus) -> Fixture {
        fixture_with(status, TimeDelta::hours(1), Some(newsletter), false)
    }

    #[test]
    fn it_delivers_confirmation_requests() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
        assert_eq!(f.handler.kinds(), vec![OutboxKind::ConfirmationRequest]);
    }

    #[tokio::test]
    async fn a_pending_current_subscription_to_a_published_newsletter_is_sent() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert_eq!(
            *f.mailer.sent.lock().unwrap(),
            vec![(f.message.id, f.token)]
        );
    }

    #[tokio::test]
    async fn an_unpublished_newsletter_still_gets_its_confirmation_request() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Unpublished);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert_eq!(f.mailer.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_subscription_that_is_no_longer_pending_is_discarded_by_status_name() {
        for (status, reason) in [
            (SubscriptionStatus::Confirmed, "subscription is confirmed"),
            (
                SubscriptionStatus::Unsubscribed,
                "subscription is unsubscribed",
            ),
            (SubscriptionStatus::Removed, "subscription is removed"),
            (SubscriptionStatus::Closed, "subscription is closed"),
        ] {
            let f = fixture(status, NewsletterStatus::Published);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded(reason.to_string())
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_pending_subscription_past_the_window_is_discarded() {
        let f = fixture_with(
            SubscriptionStatus::Pending,
            TimeDelta::hours(48),
            Some(NewsletterStatus::Published),
            false,
        );

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Discarded("subscription expired".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_deleted_purged_or_missing_newsletter_is_discarded() {
        for f in [
            fixture(SubscriptionStatus::Pending, NewsletterStatus::Deleted),
            fixture_with(
                SubscriptionStatus::Pending,
                TimeDelta::hours(1),
                Some(NewsletterStatus::Published),
                true,
            ),
            fixture_with(
                SubscriptionStatus::Pending,
                TimeDelta::hours(1),
                None,
                false,
            ),
        ] {
            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded("newsletter deleted".to_string())
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_missing_subscription_is_dead() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
        *f.datastore.subscription.lock().unwrap() = None;

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("subscription not found".to_string())
        );
    }

    #[tokio::test]
    async fn an_undecodable_payload_is_dead() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
        let handler = NewsletterDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(None),
            window(),
        );

        assert_eq!(
            handler.deliver(&f.message).await,
            DeliveryResult::Dead("undecodable payload: bad json".to_string())
        );
    }

    #[tokio::test]
    async fn a_datastore_error_is_retryable_without_the_error_text() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
        *f.datastore.subscription_lookup_fails.lock().unwrap() = true;

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Retryable("subscription lookup failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_newsletter_lookup_error_is_retryable_and_sends_nothing() {
        let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
        *f.datastore.newsletter_lookup_fails.lock().unwrap() = true;

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Retryable("newsletter lookup failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn mailer_failures_map_to_the_delivery_result() {
        for (error, expected) in [
            (
                SendError::Retryable("x".to_string()),
                DeliveryResult::Retryable("x".to_string()),
            ),
            (
                SendError::Rejected("y".to_string()),
                DeliveryResult::Dead("y".to_string()),
            ),
        ] {
            let f = fixture(SubscriptionStatus::Pending, NewsletterStatus::Published);
            *f.mailer.outcome.lock().unwrap() = Some(error);

            assert_eq!(f.handler.deliver(&f.message).await, expected);
        }
    }
}
