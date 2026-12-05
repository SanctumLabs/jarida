use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::entities::subscription::Subscription;
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::email::EmailAddress;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
use crate::domain::outbox::values::outbox_message::OutboxMessage;
use chrono::{DateTime, Utc};

/// What Subscribe and Confirm need to know about a Newsletter: whether it accepts them, and what
/// to call it in the Confirmation Request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsletterSummary {
    pub id: NewsletterId,
    pub name: NewsletterName,
    /// A Permanently Deleted Newsletter is [NewsletterStatus::Deleted].
    pub status: NewsletterStatus,
    /// Whether the Newsletter was purged: Permanently Deleted, its name and slug freed, and its
    /// Subscriptions Closed. Admin operations treat it as gone.
    pub purged: bool,
}

/// What [SubscriptionDatastorePort::end_subscription] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOutcome {
    /// The ending was stored, with its Audit Event.
    Ended,
    /// The Subscription had already Ended when written, with this status at this time. Nothing
    /// was stored, the Audit Event included.
    AlreadyEnded(SubscriptionStatus, DateTime<Utc>),
}

/// `SubscriptionDatastorePort` represents a store of Subscriptions and their Subscribers.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Every Confirmation Request leaves exactly one [ConfirmationToken] behind, so the number of
/// Confirmation Requests ever sent to a Subscriber only grows. The writes below take that number
/// as the caller last read it (`expected_requests`): the caller decided from what it read that
/// the write is allowed, so the writes MUST check, atomically with writing, that it is unchanged.
/// They check the latest Subscription to the Newsletter the caller read the same way, because the
/// caller reads the latest Subscription and the count in separate steps: a concurrent Subscribe
/// can commit between them, so the count alone can match a state the caller never saw.
/// Concurrent writes for one Subscriber are serialised.
///
/// The caller also read the Newsletter, but it can be Deleted before the write. So every write
/// re-checks the Newsletter's status atomically with writing, and a write and a change of the
/// Newsletter's status are serialised: once a Delete has committed, no Subscribe write for that
/// Newsletter succeeds.
///
/// A write that stores a Confirmation Token also takes the outbox `message` that owes its
/// Confirmation Request, and MUST record it in the same transaction, after the writes it
/// describes: the token and the message commit together or not at all.
///
/// Every write takes the [AuditEvent] that describes it and MUST store the event in the same
/// transaction, recorded before the writes it describes, so the change records of those writes
/// name the event's Actor. When a write is refused, the event is not stored either.
pub trait SubscriptionDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously find the Newsletter `id`, whatever its status, if it exists.
    fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<NewsletterSummary>, anyhow::Error>> + Send;

    /// Asynchronously find the Subscriber with `email`, if any.
    fn find_subscriber(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Option<Subscriber>, SubscribeError>> + Send;

    /// Asynchronously find `subscriber`'s most recent [Subscription] to the Newsletter
    /// `newsletter_id` by Subscribed At, if any. Its `confirmation_requested_at` is when its newest
    /// Confirmation Token was issued.
    fn find_latest_subscription(
        &self,
        subscriber: &Subscriber,
        newsletter_id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<Subscription>, SubscribeError>> + Send;

    /// Asynchronously find when every Confirmation Request ever sent to `subscriber` was sent,
    /// across all their Subscriptions, oldest first.
    fn find_confirmation_requests(
        &self,
        subscriber: &Subscriber,
    ) -> impl Future<Output = Result<Vec<DateTime<Utc>>, SubscribeError>> + Send;

    /// Asynchronously persist a new [Subscription] and the [ConfirmationToken] of its first
    /// Confirmation Request, all or nothing. Its Subscriber is inserted when new; an existing
    /// Subscriber is left as stored, so their Subscriber Name stays the first one they gave.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::NewsletterUnavailable] if the Subscription's Newsletter is
    ///   not Published when written.
    /// - MUST return [SubscribeError::ChangedConcurrently] if a different Subscriber with the same
    ///   Email Address already exists, if the Subscriber's latest Subscription to the Newsletter by
    ///   Subscribed At is not `expected_latest` (`None`: they have none), or if the Subscriber has
    ///   been sent other than `expected_requests` Confirmation Requests, to any Newsletter.
    ///
    /// Nothing is persisted in any of these cases.
    fn insert_subscription(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_latest: Option<&SubscriptionId>,
        expected_requests: usize,
        event: &AuditEvent,
        message: &OutboxMessage<NewsletterOutbox>,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;

    /// Asynchronously record another Confirmation Request for an existing Pending [Subscription]:
    /// store `token` as its newest Confirmation Token, issued at the Subscription's
    /// `confirmation_requested_at`. Earlier tokens keep identifying the Subscription.
    ///
    /// # Errors
    ///
    /// - MUST return [SubscribeError::NewsletterUnavailable] if the Subscription's Newsletter is
    ///   not Published when written.
    /// - MUST return [SubscribeError::ChangedConcurrently] if `subscription` is no longer its
    ///   Subscriber's latest Subscription to the Newsletter, is no longer Pending, or if the
    ///   Subscriber has been sent other than `expected_requests` Confirmation Requests.
    ///
    /// Nothing is persisted in any of these cases.
    fn renew_confirmation_request(
        &self,
        subscription: &Subscription,
        token: &ConfirmationToken,
        expected_requests: usize,
        event: &AuditEvent,
        message: &OutboxMessage<NewsletterOutbox>,
    ) -> impl Future<Output = Result<(), SubscribeError>> + Send;

    /// Asynchronously find the [Subscription] that was given `token`, if any. Its
    /// `confirmation_requested_at` is when its newest token was issued.
    fn find_subscription_by_token(
        &self,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<Option<Subscription>, ConfirmError>> + Send;

    /// Asynchronously store the current Subscription Status of an existing [Subscription].
    ///
    /// MUST be serialized with the Subscribe writes for the same Subscriber, so a Confirmation
    /// Request is never recorded for a Subscription after it became Confirmed.
    ///
    /// # Errors
    ///
    /// - MUST return [ConfirmError::NewsletterDeleted], and store nothing, if the Subscription's
    ///   Newsletter is Deleted when written.
    fn update_subscription_status(
        &self,
        subscription: &Subscription,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), ConfirmError>> + Send;

    /// Asynchronously find the [Subscription] `id`, whatever its status, if it exists.
    fn find_subscription(
        &self,
        id: &SubscriptionId,
    ) -> impl Future<Output = Result<Option<Subscription>, anyhow::Error>> + Send;

    /// Asynchronously find the latest [Subscription] to the Newsletter `newsletter_id` of the
    /// Subscriber with `email`, whatever its status: the latest by Subscribed At, then by id.
    fn find_latest_subscription_by_email(
        &self,
        newsletter_id: &NewsletterId,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Option<Subscription>, anyhow::Error>> + Send;

    /// Asynchronously store the ending of `subscription`: its Ended status and `ended_at`, as the
    /// entity holds them.
    ///
    /// Whatever the Newsletter's status, it MUST take its locks in the order every ending takes:
    /// record `event`, then the Newsletter, then the Subscriber, then the Subscription. Under the
    /// Subscription's lock it MUST re-read the stored status and write only a Pending or
    /// Confirmed Subscription. If the Subscription has already Ended (a concurrent Unsubscribe,
    /// Removal or purge committed first), it stores nothing, `event` included, and returns
    /// [EndOutcome::AlreadyEnded] with the stored status and ended time.
    fn end_subscription(
        &self,
        subscription: &Subscription,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<EndOutcome, anyhow::Error>> + Send;
}
