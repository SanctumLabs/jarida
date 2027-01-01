use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::actor::Actor;
use crate::domain::newsletter::entities::id::{IssueId, SubscriptionId};
use crate::domain::shared::ids::{AccountId, NewsletterId};

/// What happened. Names are dotted `<resource>.<event>` strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditAction {
    OwnerCreated,
    AccountInvited,
    InviteResent,
    InviteRevoked,
    AccountActivated,
    AccountRemoved,
    PasswordReset,
    SessionStarted,
    SessionEnded,
    SessionRevoked,
    NewsletterCreated,
    NewsletterUpdated,
    NewsletterPublished,
    NewsletterDeleted,
    NewsletterRestored,
    NewsletterPurged,
    NewsletterSubscriptionsClosed,
    NewsletterImageUploadStarted,
    NewsletterImageChanged,
    NewsletterImageRemoved,
    SubscriptionRequested,
    SubscriptionConfirmed,
    SubscriptionUnsubscribed,
    SubscriptionRemoved,
    PublisherSignedUp,
    PublisherEmailVerified,
    PublisherProfileUpdated,
    PublisherReviewRequested,
    PublisherVerified,
    PublisherRejected,
    PublisherSuspended,
    PublisherReinstated,
    PublisherVerificationResent,
    NewsletterUnpublished,
    IssueCreated,
    IssueUpdated,
    IssueDeleted,
    IssueSent,
    IssueCancelled,
    IssueFinishedSending,
    OutboxRedriven,
}

impl AuditAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditAction::OwnerCreated => "account.owner_created",
            AuditAction::AccountInvited => "account.invited",
            AuditAction::InviteResent => "account.invite_resent",
            AuditAction::InviteRevoked => "account.invite_revoked",
            AuditAction::AccountActivated => "account.activated",
            AuditAction::AccountRemoved => "account.removed",
            AuditAction::PasswordReset => "account.password_reset",
            AuditAction::SessionStarted => "session.started",
            AuditAction::SessionEnded => "session.ended",
            AuditAction::SessionRevoked => "session.revoked",
            AuditAction::NewsletterCreated => "newsletter.created",
            AuditAction::NewsletterUpdated => "newsletter.updated",
            AuditAction::NewsletterPublished => "newsletter.published",
            AuditAction::NewsletterDeleted => "newsletter.deleted",
            AuditAction::NewsletterRestored => "newsletter.restored",
            AuditAction::NewsletterPurged => "newsletter.purged",
            AuditAction::NewsletterSubscriptionsClosed => "newsletter.subscriptions_closed",
            AuditAction::NewsletterImageUploadStarted => "newsletter.image_upload_started",
            AuditAction::NewsletterImageChanged => "newsletter.image_changed",
            AuditAction::NewsletterImageRemoved => "newsletter.image_removed",
            AuditAction::SubscriptionRequested => "subscription.requested",
            AuditAction::SubscriptionConfirmed => "subscription.confirmed",
            AuditAction::SubscriptionUnsubscribed => "subscription.unsubscribed",
            AuditAction::SubscriptionRemoved => "subscription.removed",
            AuditAction::PublisherSignedUp => "publisher.signed_up",
            AuditAction::PublisherEmailVerified => "publisher.email_verified",
            AuditAction::PublisherProfileUpdated => "publisher.profile_updated",
            AuditAction::PublisherReviewRequested => "publisher.review_requested",
            AuditAction::PublisherVerified => "publisher.verified",
            AuditAction::PublisherRejected => "publisher.rejected",
            AuditAction::PublisherSuspended => "publisher.suspended",
            AuditAction::PublisherReinstated => "publisher.reinstated",
            AuditAction::PublisherVerificationResent => "publisher.verification_resent",
            AuditAction::NewsletterUnpublished => "newsletter.unpublished",
            AuditAction::IssueCreated => "issue.created",
            AuditAction::IssueUpdated => "issue.updated",
            AuditAction::IssueDeleted => "issue.deleted",
            AuditAction::IssueSent => "issue.sent",
            AuditAction::IssueCancelled => "issue.cancelled",
            AuditAction::IssueFinishedSending => "issue.finished_sending",
            AuditAction::OutboxRedriven => "outbox.redriven",
        }
    }
}

/// What the action was done to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    kind: &'static str,
    id: String,
}

impl Resource {
    pub fn account(id: &AccountId) -> Self {
        Self {
            kind: "account",
            id: id.as_uuid().to_string(),
        }
    }

    pub fn newsletter(id: &NewsletterId) -> Self {
        Self {
            kind: "newsletter",
            id: id.as_uuid().to_string(),
        }
    }

    pub fn issue(id: &IssueId) -> Self {
        Self {
            kind: "issue",
            id: id.as_uuid().to_string(),
        }
    }

    pub fn subscription(id: &SubscriptionId) -> Self {
        Self {
            kind: "subscription",
            id: id.as_uuid().to_string(),
        }
    }

    /// The outbox's Dead messages, taken together: one re-drive can change thousands.
    pub fn dead_messages() -> Self {
        Self {
            kind: "outbox",
            id: "dead".to_string(),
        }
    }

    pub fn session(id: &Uuid) -> Self {
        Self {
            kind: "session",
            id: id.to_string(),
        }
    }

    pub fn kind(&self) -> &'static str {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

/// An append-only record of an action. Details never hold secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEvent {
    occurred_at: DateTime<Utc>,
    actor: Actor,
    action: AuditAction,
    resource: Resource,
    details: BTreeMap<String, String>,
}

impl AuditEvent {
    pub fn now(actor: Actor, action: AuditAction, resource: Resource) -> Self {
        Self::at(Utc::now(), actor, action, resource)
    }

    /// An event that occurred at `occurred_at`, such as one that is part of another event and
    /// shares its time.
    pub fn at(
        occurred_at: DateTime<Utc>,
        actor: Actor,
        action: AuditAction,
        resource: Resource,
    ) -> Self {
        Self {
            occurred_at,
            actor,
            action,
            resource,
            details: BTreeMap::new(),
        }
    }

    pub fn with_detail(mut self, key: &str, value: impl Into<String>) -> Self {
        self.details.insert(key.to_string(), value.into());
        self
    }

    pub fn occurred_at(&self) -> DateTime<Utc> {
        self.occurred_at
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    pub fn action(&self) -> AuditAction {
        self.action
    }

    pub fn resource(&self) -> &Resource {
        &self.resource
    }

    pub fn details(&self) -> &BTreeMap<String, String> {
        &self.details
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::newsletter::entities::id::SubscriptionId;

    fn cli() -> Actor {
        Actor::Cli {
            os_user: "root".to_string(),
        }
    }

    #[test]
    fn every_action_has_a_dotted_name() {
        let expected = [
            (AuditAction::OwnerCreated, "account.owner_created"),
            (AuditAction::AccountInvited, "account.invited"),
            (AuditAction::InviteResent, "account.invite_resent"),
            (AuditAction::InviteRevoked, "account.invite_revoked"),
            (AuditAction::AccountActivated, "account.activated"),
            (AuditAction::AccountRemoved, "account.removed"),
            (AuditAction::PasswordReset, "account.password_reset"),
            (AuditAction::SessionStarted, "session.started"),
            (AuditAction::SessionEnded, "session.ended"),
            (AuditAction::SessionRevoked, "session.revoked"),
            (AuditAction::NewsletterCreated, "newsletter.created"),
            (AuditAction::NewsletterUpdated, "newsletter.updated"),
            (AuditAction::NewsletterPublished, "newsletter.published"),
            (AuditAction::NewsletterDeleted, "newsletter.deleted"),
            (AuditAction::NewsletterRestored, "newsletter.restored"),
            (AuditAction::NewsletterPurged, "newsletter.purged"),
            (
                AuditAction::NewsletterSubscriptionsClosed,
                "newsletter.subscriptions_closed",
            ),
            (
                AuditAction::NewsletterImageUploadStarted,
                "newsletter.image_upload_started",
            ),
            (
                AuditAction::NewsletterImageChanged,
                "newsletter.image_changed",
            ),
            (
                AuditAction::NewsletterImageRemoved,
                "newsletter.image_removed",
            ),
            (AuditAction::SubscriptionRequested, "subscription.requested"),
            (AuditAction::SubscriptionConfirmed, "subscription.confirmed"),
            (
                AuditAction::SubscriptionUnsubscribed,
                "subscription.unsubscribed",
            ),
            (AuditAction::SubscriptionRemoved, "subscription.removed"),
            (AuditAction::PublisherSignedUp, "publisher.signed_up"),
            (
                AuditAction::PublisherEmailVerified,
                "publisher.email_verified",
            ),
            (
                AuditAction::PublisherProfileUpdated,
                "publisher.profile_updated",
            ),
            (
                AuditAction::PublisherReviewRequested,
                "publisher.review_requested",
            ),
            (AuditAction::PublisherVerified, "publisher.verified"),
            (AuditAction::PublisherRejected, "publisher.rejected"),
            (AuditAction::PublisherSuspended, "publisher.suspended"),
            (AuditAction::PublisherReinstated, "publisher.reinstated"),
            (
                AuditAction::PublisherVerificationResent,
                "publisher.verification_resent",
            ),
            (AuditAction::NewsletterUnpublished, "newsletter.unpublished"),
            (AuditAction::IssueCreated, "issue.created"),
            (AuditAction::IssueUpdated, "issue.updated"),
            (AuditAction::IssueDeleted, "issue.deleted"),
            (AuditAction::IssueSent, "issue.sent"),
            (AuditAction::IssueCancelled, "issue.cancelled"),
            (AuditAction::IssueFinishedSending, "issue.finished_sending"),
            (AuditAction::OutboxRedriven, "outbox.redriven"),
        ];
        for (action, name) in expected {
            assert_eq!(action.as_str(), name);
        }
    }

    #[test]
    fn details_are_kept_in_key_order() {
        let id = AccountId::new();
        let event = AuditEvent::now(cli(), AuditAction::AccountInvited, Resource::account(&id))
            .with_detail("role", "admin")
            .with_detail("email", "a@example.com");

        let keys: Vec<&str> = event.details().keys().map(String::as_str).collect();
        assert_eq!(keys, ["email", "role"]);
        assert_eq!(event.resource().kind(), "account");
        assert_eq!(event.resource().id(), id.as_uuid().to_string());
        assert_eq!(event.action(), AuditAction::AccountInvited);
    }

    #[test]
    fn an_event_at_a_time_keeps_that_time() {
        let at = DateTime::parse_from_rfc3339("2026-11-14T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let id = AccountId::new();

        let event = AuditEvent::at(
            at,
            cli(),
            AuditAction::AccountRemoved,
            Resource::account(&id),
        );

        assert_eq!(event.occurred_at(), at);
        assert!(event.details().is_empty());
    }

    #[test]
    fn session_resource_uses_the_uuid() {
        let uuid = Uuid::new_v4();
        let resource = Resource::session(&uuid);
        assert_eq!(resource.kind(), "session");
        assert_eq!(resource.id(), uuid.to_string());
    }

    #[test]
    fn newsletter_resource_uses_the_uuid() {
        let id = NewsletterId::new();
        let resource = Resource::newsletter(&id);
        assert_eq!(resource.kind(), "newsletter");
        assert_eq!(resource.id(), id.as_uuid().to_string());
    }

    #[test]
    fn subscription_resource_uses_the_uuid() {
        let id = SubscriptionId::new();
        let resource = Resource::subscription(&id);
        assert_eq!(resource.kind(), "subscription");
        assert_eq!(resource.id(), id.as_uuid().to_string());
    }
}
