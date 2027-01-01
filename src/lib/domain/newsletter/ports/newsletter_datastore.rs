use crate::domain::access::ports::dto::authenticated_account::PublisherStanding;
use crate::domain::audit::AuditEvent;
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::slug::Slug;
use crate::domain::shared::ids::AccountId;
use chrono::{DateTime, Utc};
use std::num::NonZeroUsize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SaveNewsletterError {
    /// Another Newsletter that is not Permanently Deleted has the Newsletter Name.
    #[error("a newsletter with this name already exists")]
    NameTaken,

    /// The Owner's Publisher standing is no longer the one the caller acted on, as for
    /// [UpdateNewsletterStoreError::StandingChanged].
    #[error("the publisher's standing changed while the newsletter was being created")]
    StandingChanged,

    /// The Owner already owns `max_owned` Newsletters that are not Permanently Deleted.
    #[error("the owner already owns as many newsletters as they may")]
    LimitReached,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum UpdateNewsletterStoreError {
    /// Another Newsletter that is not Permanently Deleted has the Newsletter Name.
    #[error("a newsletter with this name already exists")]
    NameTaken,

    /// The Newsletter is no longer in the status the caller read: a concurrent write changed it.
    #[error("the newsletter changed while it was being updated")]
    StatusChanged,

    /// The Owner's Publisher standing is no longer the one the caller acted on: a concurrent
    /// review, suspension or reinstatement changed it.
    #[error("the publisher's standing changed while the newsletter was being updated")]
    StandingChanged,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum StartImageUploadStoreError {
    /// The Newsletter is Deleted, Permanently Deleted or missing: it was not when the caller read
    /// it.
    #[error("the newsletter is deleted")]
    Deleted,

    /// The Owner's Publisher standing is no longer the one the caller acted on, as for
    /// [UpdateNewsletterStoreError::StandingChanged].
    #[error("the publisher's standing changed while the upload was being started")]
    StandingChanged,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ConfirmImageStoreError {
    /// The key is not a `pending` upload of that kind for that Newsletter, or it has expired.
    #[error("the upload is not pending")]
    NotPending,

    /// The Newsletter is Deleted: it was not when the caller read it.
    #[error("the newsletter changed while its image was being changed")]
    StatusChanged,

    /// The Owner's Publisher standing is no longer the one the caller acted on, as for
    /// [UpdateNewsletterStoreError::StandingChanged].
    #[error("the publisher's standing changed while the image was being changed")]
    StandingChanged,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// `NewsletterDatastorePort` represents a store of Newsletters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Every write takes the [AuditEvent] of the change, which the datastore MUST persist first, in
/// the same transaction as the write.
///
/// A Deleted Newsletter whose Restore Window has passed is Permanently Deleted, and the datastore
/// is told so by the `purgeable_before` of a write: every Deleted Newsletter with `deleted_at <
/// purgeable_before` is. It frees its Newsletter Name and Slug by being purged, which the write
/// does when the name or Slug collides, under a lock so concurrent writes cannot both claim them,
/// unless the purge worker did it first (see
/// [NewsletterPurgePort](crate::domain::newsletter::ports::newsletter_purge::NewsletterPurgePort)).
/// A purged Newsletter is never returned by any read below, and never appears in the domain;
/// only [Self::find_purged_owner] tells that one existed.
pub trait NewsletterDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously store a new Newsletter and return the Slug it was stored under.
    ///
    /// Under a lock, it MUST first purge every Permanently Deleted Newsletter whose name key
    /// ([NewsletterName::key](crate::domain::newsletter::values::newsletter_name::NewsletterName::key))
    /// or Slug collides, writing a `newsletter.purged` Audit Event for each with the same actor as
    /// `event`, before `event` itself. Then it stores the Newsletter under the first free of the
    /// Newsletter's Slug, then that Slug with `-2`, `-3`, and so on.
    ///
    /// A Publisher's create passes `expected_standing`, re-checked as in [Self::update] before
    /// any Newsletter row is locked. An unreviewed Publisher's also passes `max_owned`: the
    /// datastore then counts, under a lock of the Owner's Profile that excludes every other
    /// create by them, the Newsletters the Owner owns that are not Permanently Deleted (any
    /// status, Deleted within the Restore Window included), so concurrent creates cannot pass
    /// the cap together. `max_owned` is ignored without `expected_standing`.
    ///
    /// # Errors
    ///
    /// - MUST return [SaveNewsletterError::StandingChanged] when `expected_standing` is given and
    ///   does not match, as in [Self::update]. Nothing is persisted then.
    /// - MUST return [SaveNewsletterError::LimitReached] when the Owner already owns `max_owned`
    ///   such Newsletters. Nothing is persisted then.
    /// - MUST return [SaveNewsletterError::NameTaken] if another Newsletter that is not purged has
    ///   the same name key. Nothing is persisted then.
    fn insert(
        &self,
        newsletter: &Newsletter,
        purgeable_before: DateTime<Utc>,
        expected_standing: Option<&PublisherStanding>,
        max_owned: Option<NonZeroUsize>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<Slug, SaveNewsletterError>> + Send;

    /// Asynchronously store the current state of an existing Newsletter, which the caller changed
    /// from the state it read with status `read_status`: everything [Newsletter] holds but its
    /// Slug, `created_by` and images, including its `owner_id` and `status_before_delete`. Purges
    /// as [Self::insert] does when the name collides.
    ///
    /// A Publisher's Publish, Unpublish, edit, Delete and Restore pass `expected_standing`, the
    /// standing the Publisher was authenticated with. The datastore then re-checks it against the
    /// stored Publisher Profile of the Newsletter's Owner, under a lock that a change of that
    /// Profile waits for, so the write cannot land after a suspension that the caller did not see.
    /// The image writes below re-check it the same way.
    ///
    /// # Errors
    ///
    /// - MUST return [UpdateNewsletterStoreError::StandingChanged] when `expected_standing` is
    ///   given and the Owner has no Publisher Profile, its Review Status differs, or the Owner's
    ///   Account is no longer Active (a removal that the caller did not see), atomically with
    ///   writing. Nothing is persisted then.
    /// - MUST return [UpdateNewsletterStoreError::StatusChanged] unless the stored status equals
    ///   `read_status`, atomically with writing. Nothing is persisted then.
    /// - MUST return [UpdateNewsletterStoreError::NameTaken] if another Newsletter that is not
    ///   purged has the same name key, once collisions are purged.
    fn update(
        &self,
        newsletter: &Newsletter,
        read_status: NewsletterStatus,
        expected_standing: Option<&PublisherStanding>,
        purgeable_before: DateTime<Utc>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), UpdateNewsletterStoreError>> + Send;

    /// Asynchronously find a Newsletter that is not purged, in any status.
    fn find(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<Newsletter>, anyhow::Error>> + Send;

    /// Asynchronously find who owned a purged Newsletter: one that was Permanently Deleted and
    /// that [Self::find] no longer returns. `None` if no purged Newsletter has this id. Only
    /// Restore asks, to tell whoever could manage it that it is gone for good rather than unknown.
    fn find_purged_owner(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<AccountId>, anyhow::Error>> + Send;

    /// Asynchronously list the Published Newsletters on `page`, the most recently Published
    /// first.
    fn list_published(
        &self,
        page: Page,
    ) -> impl Future<Output = Result<Vec<Newsletter>, anyhow::Error>> + Send;

    /// Asynchronously list every Newsletter that is not purged, in any status, newest first; only
    /// those whose `owner_id` is `owner`, when it is given.
    fn list_for_admins(
        &self,
        owner: Option<&AccountId>,
    ) -> impl Future<Output = Result<Vec<Newsletter>, anyhow::Error>> + Send;

    /// Asynchronously record that an upload of `kind` for the Newsletter, which the caller read,
    /// was issued under `key`: it is `pending` until `expires_at`.
    ///
    /// A Publisher passes `expected_standing`, re-checked as in [Self::update], before the
    /// Newsletter's row is locked.
    ///
    /// # Errors
    ///
    /// - MUST return [StartImageUploadStoreError::StandingChanged] when `expected_standing` is
    ///   given and does not match, as in [Self::update]. Nothing is persisted then.
    /// - MUST return [StartImageUploadStoreError::Deleted] unless the Newsletter is Draft,
    ///   Published or Unpublished, judged under a lock that waits for an uncommitted Delete.
    ///   Nothing is persisted then.
    fn start_image_upload(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        key: &ObjectKey,
        expires_at: DateTime<Utc>,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), StartImageUploadStoreError>> + Send;

    /// Asynchronously make the pending upload under `key` the `current` image of `kind` of the
    /// Newsletter, which the caller read and gave that image. The previous `current` image
    /// becomes `replaced`, and its key is returned.
    ///
    /// A Publisher passes `expected_standing`, re-checked as in [Self::update], before the
    /// Newsletter's row is locked.
    ///
    /// # Errors
    ///
    /// - MUST return [ConfirmImageStoreError::StandingChanged] when `expected_standing` is given
    ///   and does not match, as in [Self::update].
    ///
    /// Under the Newsletter's row lock, atomically with writing:
    ///
    /// - MUST return [ConfirmImageStoreError::NotPending] unless `key` is a `pending` upload of
    ///   `kind` for this Newsletter that has not expired.
    /// - MUST return [ConfirmImageStoreError::StatusChanged] if the Newsletter is Deleted.
    ///
    /// Nothing is persisted then.
    #[allow(clippy::too_many_arguments)]
    fn confirm_image(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        key: &ObjectKey,
        size_bytes: u64,
        content_type: ImageContentType,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<Option<ObjectKey>, ConfirmImageStoreError>> + Send;

    /// Asynchronously clear the image of `kind` of the Newsletter, which the caller read and
    /// cleared. The `current` image becomes `replaced`, and its key is returned.
    ///
    /// A Publisher passes `expected_standing`, re-checked as in [Self::update], before the
    /// Newsletter's row is locked.
    ///
    /// # Errors
    ///
    /// - MUST return [ConfirmImageStoreError::StandingChanged] when `expected_standing` is given
    ///   and does not match, as in [Self::update]. Nothing is persisted then.
    /// - MUST return [ConfirmImageStoreError::StatusChanged] if the Newsletter is Deleted, under
    ///   its row lock.
    fn remove_image(
        &self,
        newsletter: &Newsletter,
        kind: ImageKind,
        expected_standing: Option<&PublisherStanding>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<Option<ObjectKey>, ConfirmImageStoreError>> + Send;
}
