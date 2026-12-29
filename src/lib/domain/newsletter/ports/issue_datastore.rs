use std::future::Future;

use crate::domain::access::ports::dto::authenticated_account::PublisherStanding;
use crate::domain::access::values::PostalAddress;
use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::Issue;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::issue::DeliveryCounts;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::shared::ids::AccountId;

/// Why an Issue write was not stored. Nothing is persisted with any of these.
#[derive(Debug, thiserror::Error)]
pub enum SaveIssueError {
    /// The Publisher's standing changed since they were authenticated: see
    /// [IssueDatastorePort::insert].
    #[error("the publisher's standing changed")]
    StandingChanged,

    /// The stored Issue is not the one the caller read (another write landed first), or it is
    /// gone.
    #[error("the issue changed meanwhile")]
    Changed,

    /// The Newsletter was Deleted or Purged after the caller read it.
    #[error("the newsletter was deleted")]
    NewsletterDeleted,

    /// A Send found the Newsletter not Published (Unpublished meanwhile, or never Published).
    #[error("the newsletter is not published")]
    NewsletterNotPublished,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// Where Issues are kept. Every write stores its Audit Event in the same transaction.
///
/// A Publisher's write passes `expected_standing`, the standing they were authenticated with.
/// The datastore re-checks it against the stored Publisher Profile of `owner` (the Newsletter's
/// owning Account), under the same lock that Newsletter writes take, so the write cannot land
/// after a suspension the caller did not see. A staff write passes `None`.
///
/// Every write also MUST return [SaveIssueError::NewsletterDeleted] if the Issue's Newsletter is
/// Deleted or Purged, checked under a lock that a Newsletter Delete waits for, so no write lands
/// after a Delete the caller did not see.
pub trait IssueDatastorePort: Send + Sync + Clone + 'static {
    /// Stores a new Issue.
    ///
    /// # Errors
    ///
    /// MUST return [SaveIssueError::StandingChanged] as described on the trait.
    fn insert(
        &self,
        issue: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), SaveIssueError>> + Send;

    /// Stores `issue`, the caller's change to `read`, the Issue as they read it.
    ///
    /// # Errors
    ///
    /// - MUST return [SaveIssueError::StandingChanged] as described on the trait.
    /// - MUST return [SaveIssueError::Changed] unless the stored Issue is still at `read`'s
    ///   [version](Issue::version), atomically with writing. Two writes from the same read
    ///   cannot both land.
    fn update(
        &self,
        issue: &Issue,
        read: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), SaveIssueError>> + Send;

    /// Deletes a Draft.
    ///
    /// # Errors
    ///
    /// - MUST return [SaveIssueError::StandingChanged] as described on the trait.
    /// - MUST return [SaveIssueError::Changed] unless the stored Issue is still a Draft,
    ///   atomically with deleting.
    fn delete(
        &self,
        issue: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), SaveIssueError>> + Send;

    /// Stores `issue`, just moved to Sending from `read`, and starts its fan-out, in one
    /// transaction with `event`.
    ///
    /// # Errors
    ///
    /// - As [IssueDatastorePort::update].
    /// - MUST return [SaveIssueError::NewsletterNotPublished] unless the Newsletter is Published,
    ///   checked under the lock an Unpublish waits for, so no Send lands after an Unpublish
    ///   (or a Suspension, which Unpublishes) the caller did not see.
    fn send(
        &self,
        issue: &Issue,
        read: &Issue,
        owner: &AccountId,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), SaveIssueError>> + Send;

    /// The Postal Address on `owner`'s Publisher Profile; `None` if it has none, or `owner` has
    /// no Profile.
    fn postal_address_of(
        &self,
        owner: &AccountId,
    ) -> impl Future<Output = Result<Option<PostalAddress>, anyhow::Error>> + Send;

    /// The Newsletter the Issues belong to, unless it is purged, in any status. The Issue
    /// service reads it to decide who may manage its Issues.
    fn find_newsletter(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<Newsletter>, anyhow::Error>> + Send;

    /// The Issue `id` of the Newsletter `newsletter_id`; `None` if it does not exist or belongs
    /// to another Newsletter.
    fn find(
        &self,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<Option<Issue>, anyhow::Error>> + Send;

    /// The Issue `id`, whichever Newsletter it belongs to. For delivery, which knows only the id.
    fn find_by_id(
        &self,
        id: &IssueId,
    ) -> impl Future<Output = Result<Option<Issue>, anyhow::Error>> + Send;

    /// How far the emails of the Issue `id` of the Newsletter `newsletter_id` have got, all read at
    /// one moment; `None` as [IssueDatastorePort::find]. It counts them, so it is not for a list.
    fn delivery(
        &self,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> impl Future<Output = Result<Option<DeliveryCounts>, anyhow::Error>> + Send;

    /// One page of a Newsletter's Issues, newest first.
    fn list(
        &self,
        newsletter_id: &NewsletterId,
        page: Page,
    ) -> impl Future<Output = Result<Vec<Issue>, anyhow::Error>> + Send;
}
