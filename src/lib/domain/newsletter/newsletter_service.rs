/*!
Module `newsletter_service` provides the canonical implementation of the [NewsletterServicePort]
port. All newsletter-lifecycle logic is defined here.
*/

use crate::domain::access::ports::dto::authenticated_account::{
    AuthenticatedAccount, PublisherStanding,
};
use crate::domain::audit::{AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::{
    Newsletter, Publication, RestoreRefused, Unpublish, UnpublishRefused,
};
use crate::domain::newsletter::permission::{
    may_manage, may_publish, may_unpublish, may_upload_images, may_write,
};
use crate::domain::newsletter::ports::dto::newsletter::{
    ConfirmImageError, CreateNewsletter, CreateNewsletterError, DeleteNewsletterError,
    GetNewsletterError, ImageUploadError, ListNewslettersError, Page, PublishNewsletterError,
    RemoveImageError, RestoreNewsletterError, UnpublishError, UpdateNewsletter,
    UpdateNewsletterError,
};
use crate::domain::newsletter::ports::newsletter_datastore::{
    ConfirmImageStoreError, NewsletterDatastorePort, SaveNewsletterError,
    StartImageUploadStoreError, UpdateNewsletterStoreError,
};
use crate::domain::newsletter::ports::newsletter_images::{
    ImageInspection, ImageUpload, NewsletterImagesPort,
};
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::image_size::{ImageSize, ImageSizeError};
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use crate::domain::newsletter::values::slug::Slug;
use chrono::{DateTime, Utc};
use std::num::NonZeroUsize;

/// How many times a change is attempted when a concurrent write changes the Newsletter between
/// reading it and storing the change.
const ATTEMPTS: usize = 2;

/// Canonical implementation of the [NewsletterServicePort] port, through which the Newsletter
/// lifecycle is consumed.
#[derive(Debug, Clone)]
pub struct NewsletterService<D, I>
where
    D: NewsletterDatastorePort,
    I: NewsletterImagesPort,
{
    datastore: D,
    images: I,
    restore_window: RestoreWindow,
    /// How many Newsletters an unreviewed Publisher may own.
    max_unreviewed_newsletters: NonZeroUsize,
}

impl<D, I> NewsletterService<D, I>
where
    D: NewsletterDatastorePort,
    I: NewsletterImagesPort,
{
    /// A service whose unreviewed Publishers may own at most `max_unreviewed_newsletters`
    /// Newsletters that are not Permanently Deleted.
    pub fn new(
        datastore: D,
        images: I,
        restore_window: RestoreWindow,
        max_unreviewed_newsletters: NonZeroUsize,
    ) -> Self {
        Self {
            datastore,
            images,
            restore_window,
            max_unreviewed_newsletters,
        }
    }

    /// Delete an object that no longer belongs to any Newsletter. The change that made it
    /// unreachable is already committed, so a failure is only logged: the object is orphaned.
    async fn discard(&self, key: &ObjectKey) {
        if let Err(e) = self.images.delete(key).await {
            tracing::warn!(
                error = ?e,
                object_key = key.as_ref(),
                "could not delete an image that is no longer used"
            );
        }
    }

    /// Deleted Newsletters deleted before this are Permanently Deleted at `now`.
    fn purgeable_before(&self, now: &DateTime<Utc>) -> DateTime<Utc> {
        self.restore_window.purgeable_before(now)
    }

    /// The Newsletter, if it exists and `caller` may manage it. One they may not manage is, to
    /// them, not there.
    async fn find_managed(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Option<Newsletter>, anyhow::Error> {
        Ok(self
            .datastore
            .find(id)
            .await?
            .filter(|newsletter| may_manage(caller, newsletter)))
    }
}

/// The standing the datastore re-checks under lock when `caller` creates a Newsletter, makes one
/// live, takes it down, edits, deletes or restores it, or changes its images. Staff have none to
/// check.
fn expected_standing(caller: &AuthenticatedAccount) -> Option<&PublisherStanding> {
    if caller.account.role().is_staff() {
        None
    } else {
        caller.publisher.as_ref()
    }
}

fn event(
    caller: &AuthenticatedAccount,
    action: AuditAction,
    newsletter: &Newsletter,
) -> AuditEvent {
    AuditEvent::now(
        caller.actor(),
        action,
        Resource::newsletter(newsletter.id()),
    )
}

/// An Audit Event about one of the Newsletter's images, with the detail `kind`.
fn image_event(
    caller: &AuthenticatedAccount,
    action: AuditAction,
    newsletter: &Newsletter,
    kind: ImageKind,
) -> AuditEvent {
    event(caller, action, newsletter).with_detail("kind", kind.as_str())
}

/// Whether `key` has the shape of an upload for this Newsletter and kind:
/// `newsletters/<newsletter id>/<icon|banner>/<uuid>`.
fn is_upload_key(id: &NewsletterId, kind: ImageKind, key: &ObjectKey) -> bool {
    let prefix = format!("newsletters/{}/{}/", id.as_uuid(), kind.as_str());
    key.as_ref().strip_prefix(&prefix).is_some_and(|rest| {
        // Exactly one canonical UUID: no further path, no `..`, no other spelling of a UUID.
        uuid::Uuid::parse_str(rest).is_ok_and(|parsed| ObjectKey::upload(id, kind, parsed) == *key)
    })
}

fn size_limit(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Icon => "1 MiB",
        ImageKind::Banner => "5 MiB",
    }
}

fn changed_concurrently() -> anyhow::Error {
    anyhow::anyhow!("the newsletter kept changing while it was being updated")
}

impl<D, I> NewsletterServicePort for NewsletterService<D, I>
where
    D: NewsletterDatastorePort,
    I: NewsletterImagesPort,
{
    #[tracing::instrument(name = "Create newsletter", skip_all)]
    async fn create(
        &self,
        caller: &AuthenticatedAccount,
        req: CreateNewsletter,
    ) -> Result<Newsletter, CreateNewsletterError> {
        if !may_write(caller) {
            return Err(CreateNewsletterError::Forbidden);
        }
        let slug = Slug::from_name(&req.name);
        let draft = Newsletter::draft(req.name, slug, req.description, caller.account.id());
        let audit = event(caller, AuditAction::NewsletterCreated, &draft);
        let purgeable_before = self.purgeable_before(&Utc::now());
        // An unreviewed Publisher could otherwise reserve any number of the service-wide names.
        let standing = expected_standing(caller);
        let max_owned = standing
            .filter(|standing| !standing.review_status.is_reviewed())
            .map(|_| self.max_unreviewed_newsletters);
        // The datastore picks the Slug, suffixing it when the plain one is taken.
        let slug = match self
            .datastore
            .insert(&draft, purgeable_before, standing, max_owned, &audit)
            .await
        {
            Ok(slug) => slug,
            Err(SaveNewsletterError::NameTaken) => return Err(CreateNewsletterError::NameTaken),
            Err(SaveNewsletterError::LimitReached) => {
                return Err(CreateNewsletterError::LimitReached);
            }
            // A suspension the caller did not see. A retry would find the same stored standing.
            Err(SaveNewsletterError::StandingChanged) => {
                tracing::debug!("the publisher's standing changed while creating");
                return Err(CreateNewsletterError::Forbidden);
            }
            Err(SaveNewsletterError::Unknown(e)) => return Err(e.into()),
        };
        Ok(Newsletter::restore_from_storage(
            *draft.id(),
            draft.name().clone(),
            slug,
            draft.description().clone(),
            *draft.created_by(),
            *draft.owner_id(),
            draft.status(),
            draft.status_before_delete(),
            draft.published().copied(),
            draft.deleted().copied(),
            draft.icon().cloned(),
            draft.banner().cloned(),
        ))
    }

    #[tracing::instrument(name = "Update newsletter", skip_all)]
    async fn update(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        req: UpdateNewsletter,
    ) -> Result<Newsletter, UpdateNewsletterError> {
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(UpdateNewsletterError::NotFound)?;
            if !may_write(caller) {
                return Err(UpdateNewsletterError::Forbidden);
            }
            let read_status = newsletter.status();
            // A Deleted Newsletter is refused even when the request would change nothing.
            if read_status == NewsletterStatus::Deleted {
                return Err(UpdateNewsletterError::Deleted);
            }
            let old_name = newsletter.name().clone();
            let mut changed = Vec::new();
            if let Some(name) = req.name.clone().filter(|name| *name != old_name) {
                newsletter
                    .rename(name)
                    .map_err(|_| UpdateNewsletterError::Deleted)?;
                changed.push("name");
            }
            if let Some(description) = req
                .description
                .clone()
                .filter(|description| description != newsletter.description())
            {
                newsletter
                    .describe(description)
                    .map_err(|_| UpdateNewsletterError::Deleted)?;
                changed.push("description");
            }
            // Nothing changed, so there is nothing to write or to audit.
            if changed.is_empty() {
                return Ok(newsletter);
            }
            let mut audit = event(caller, AuditAction::NewsletterUpdated, &newsletter)
                .with_detail("fields", changed.join(","));
            if changed.contains(&"name") {
                audit = audit
                    .with_detail("old_name", old_name.as_ref())
                    .with_detail("new_name", newsletter.name().as_ref());
            }
            let purgeable_before = self.purgeable_before(&Utc::now());
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    expected_standing(caller),
                    purgeable_before,
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(UpdateNewsletterError::NameTaken);
                }
                Err(UpdateNewsletterStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while updating");
                }
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while updating; looking again");
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(UpdateNewsletterError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Publish newsletter", skip_all)]
    async fn publish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, PublishNewsletterError> {
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(PublishNewsletterError::NotFound)?;
            if !may_publish(caller) {
                return Err(PublishNewsletterError::Forbidden);
            }
            let read_status = newsletter.status();
            let now = Utc::now();
            let republish = match newsletter
                .publish(caller.account.id(), now)
                .map_err(|_| PublishNewsletterError::Deleted)?
            {
                Publication::AlreadyPublished => return Ok(newsletter),
                Publication::Published { republish } => republish,
            };
            let mut audit = event(caller, AuditAction::NewsletterPublished, &newsletter);
            if republish {
                audit = audit.with_detail("republish", "true");
            }
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    expected_standing(caller),
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while publishing; looking again");
                }
                Err(UpdateNewsletterStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while publishing");
                }
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(anyhow::anyhow!("publishing a newsletter claimed its name").into());
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(PublishNewsletterError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Unpublish newsletter", skip_all)]
    async fn unpublish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, UnpublishError> {
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(UnpublishError::NotFound)?;
            // Every Publisher but a Suspended one may take their Newsletter down, Verified or
            // not.
            if !may_unpublish(caller) {
                return Err(UnpublishError::Forbidden);
            }
            let read_status = newsletter.status();
            match newsletter.unpublish().map_err(|refused| match refused {
                UnpublishRefused::NotPublished | UnpublishRefused::Deleted => {
                    UnpublishError::NotPublished
                }
            })? {
                Unpublish::AlreadyUnpublished => return Ok(newsletter),
                Unpublish::Done => {}
            }
            let audit = event(caller, AuditAction::NewsletterUnpublished, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    expected_standing(caller),
                    self.purgeable_before(&Utc::now()),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while unpublishing; looking again");
                }
                Err(UpdateNewsletterStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while unpublishing");
                }
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(
                        anyhow::anyhow!("unpublishing a newsletter claimed its name").into(),
                    );
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(UnpublishError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Delete newsletter", skip_all)]
    async fn delete(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, DeleteNewsletterError> {
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(DeleteNewsletterError::NotFound)?;
            if !may_write(caller) {
                return Err(DeleteNewsletterError::Forbidden);
            }
            let read_status = newsletter.status();
            let now = Utc::now();
            newsletter
                .delete(caller.account.id(), now)
                .map_err(|_| DeleteNewsletterError::AlreadyDeleted)?;
            let audit = event(caller, AuditAction::NewsletterDeleted, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    expected_standing(caller),
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while deleting; looking again");
                }
                Err(UpdateNewsletterStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while deleting");
                }
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(anyhow::anyhow!("deleting a newsletter claimed its name").into());
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(DeleteNewsletterError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Restore newsletter", skip_all)]
    async fn restore(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, RestoreNewsletterError> {
        let staff = caller.account.role().is_staff();
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        // Whether the last attempt would have made the Newsletter live again.
        let mut went_live = false;
        for _ in 0..ATTEMPTS {
            let Some(mut newsletter) = self.datastore.find(id).await? else {
                // Reads hide a purged Newsletter, but it was Permanently Deleted, not never there.
                // Only staff, who may manage every Newsletter, and its Owner are told.
                let owner = self.datastore.find_purged_owner(id).await?;
                return Err(
                    if owner.is_some_and(|owner| staff || owner == caller.account.id()) {
                        RestoreNewsletterError::PermanentlyDeleted
                    } else {
                        RestoreNewsletterError::NotFound
                    },
                );
            };
            if !may_manage(caller, &newsletter) {
                return Err(RestoreNewsletterError::NotFound);
            }
            if !may_write(caller) {
                return Err(RestoreNewsletterError::Forbidden);
            }
            let read_status = newsletter.status();
            let now = Utc::now();
            let target = newsletter.restores_to();
            newsletter
                .restore(now, &self.restore_window)
                .map_err(|refused| match refused {
                    RestoreRefused::NotDeleted => RestoreNewsletterError::NotDeleted,
                    RestoreRefused::PermanentlyDeleted => {
                        RestoreNewsletterError::PermanentlyDeleted
                    }
                })?;
            // Bringing back a Newsletter that was live publishes it again.
            let goes_live = target == NewsletterStatus::Published;
            if goes_live && !may_publish(caller) {
                return Err(RestoreNewsletterError::NotVerified);
            }
            went_live = goes_live;
            let audit = event(caller, AuditAction::NewsletterRestored, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    // Every Restore is a write, so a suspension the caller did not see refuses
                    // it, whatever status it restores to.
                    expected_standing(caller),
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while restoring; looking again");
                }
                Err(UpdateNewsletterStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while restoring");
                }
                // Its name is held by its own Deleted self until the window closes, so no other
                // Newsletter can have taken it.
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(
                        anyhow::anyhow!("restoring a newsletter found its name taken").into(),
                    );
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        // A restore that goes live needed the right to Publish, so a change took that away; any
        // other restore needed only the right to write, so a change took that away.
        if standing_changed {
            return Err(if went_live {
                RestoreNewsletterError::NotVerified
            } else {
                RestoreNewsletterError::Forbidden
            });
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Start newsletter image upload", skip_all)]
    async fn start_image_upload(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        content_type: ImageContentType,
        size_bytes: u64,
    ) -> Result<ImageUpload, ImageUploadError> {
        let mut newsletter = self
            .find_managed(caller, id)
            .await?
            .ok_or(ImageUploadError::NotFound)?;
        if !may_write(caller) {
            return Err(ImageUploadError::Forbidden);
        }
        if !may_upload_images(caller) {
            return Err(ImageUploadError::NotReviewed);
        }
        // A Deleted Newsletter takes no images; the check is the entity's.
        newsletter
            .set_image(kind, None)
            .map_err(|_| ImageUploadError::Deleted)?;
        let size = ImageSize::new(kind, size_bytes).map_err(|e| match e {
            ImageSizeError::Empty => ImageUploadError::Empty,
            ImageSizeError::TooLarge { .. } => ImageUploadError::TooLarge,
        })?;
        let upload = self
            .images
            .issue_upload(id, kind, content_type, size)
            .await?;
        let audit = image_event(
            caller,
            AuditAction::NewsletterImageUploadStarted,
            &newsletter,
            kind,
        );
        // The upload is returned to the caller only once the datastore has accepted it, so a
        // refusal here (the Newsletter was Deleted since it was read) discards the issued URL
        // unseen. Issuing is local signing; the object is not written until the caller PUTs.
        self.datastore
            .start_image_upload(
                &newsletter,
                kind,
                &upload.object_key,
                upload.expires_at,
                expected_standing(caller),
                &audit,
            )
            .await
            .map_err(|e| match e {
                StartImageUploadStoreError::Deleted => ImageUploadError::Deleted,
                // A suspension the caller did not see. Nothing was stored, and a retry would
                // find the same stored standing, so the upload is refused at once.
                StartImageUploadStoreError::StandingChanged => {
                    tracing::debug!("the publisher's standing changed while starting an upload");
                    ImageUploadError::Forbidden
                }
                StartImageUploadStoreError::Unknown(e) => e.into(),
            })?;
        Ok(upload)
    }

    #[tracing::instrument(name = "Confirm newsletter image", skip_all)]
    async fn confirm_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        key: ObjectKey,
    ) -> Result<Newsletter, ConfirmImageError> {
        // What the uploaded object turned out to be, looked at once however often we retry.
        let mut inspected = None;
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(ConfirmImageError::NotFound)?;
            if !may_write(caller) {
                return Err(ConfirmImageError::Forbidden);
            }
            if !may_upload_images(caller) {
                return Err(ConfirmImageError::NotReviewed);
            }
            // Fail on a Deleted Newsletter before looking at, let alone deleting, anything.
            newsletter
                .set_image(kind, None)
                .map_err(|_| ConfirmImageError::Deleted)?;
            let (content_type, size_bytes) = match inspected {
                Some(found) => found,
                None => {
                    // Only an object under this Newsletter's own keys for this kind can be a
                    // pending upload; anything else is never inspected, so never deleted.
                    if !is_upload_key(id, kind, &key) {
                        return Err(ConfirmImageError::NotPending);
                    }
                    let found = match self.images.inspect(&key, kind).await? {
                        ImageInspection::Valid {
                            content_type,
                            size_bytes,
                        } => (content_type, size_bytes),
                        ImageInspection::Missing => {
                            return Err(ConfirmImageError::Invalid("upload not found".to_string()));
                        }
                        ImageInspection::TooLarge => {
                            self.discard(&key).await;
                            return Err(ConfirmImageError::Invalid(format!(
                                "image is larger than {}",
                                size_limit(kind)
                            )));
                        }
                        ImageInspection::NotAnImage => {
                            self.discard(&key).await;
                            return Err(ConfirmImageError::Invalid(
                                "file is not a PNG, JPEG or WebP image".to_string(),
                            ));
                        }
                    };
                    inspected = Some(found);
                    found
                }
            };
            newsletter
                .set_image(kind, Some(key.clone()))
                .map_err(|_| ConfirmImageError::Deleted)?;
            let audit = image_event(
                caller,
                AuditAction::NewsletterImageChanged,
                &newsletter,
                kind,
            );
            match self
                .datastore
                .confirm_image(
                    &newsletter,
                    kind,
                    &key,
                    size_bytes,
                    content_type,
                    expected_standing(caller),
                    &audit,
                )
                .await
            {
                Ok(replaced) => {
                    if let Some(replaced) = replaced {
                        self.discard(&replaced).await;
                    }
                    return Ok(newsletter);
                }
                Err(ConfirmImageStoreError::NotPending) => {
                    return Err(ConfirmImageError::NotPending);
                }
                Err(ConfirmImageStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while confirming; looking again");
                }
                Err(ConfirmImageStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while confirming");
                }
                Err(ConfirmImageStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(ConfirmImageError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Remove newsletter image", skip_all)]
    async fn remove_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
    ) -> Result<Newsletter, RemoveImageError> {
        // Whether the last attempt found the caller's standing changed under lock.
        let mut standing_changed = false;
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .find_managed(caller, id)
                .await?
                .ok_or(RemoveImageError::NotFound)?;
            if !may_write(caller) {
                return Err(RemoveImageError::Forbidden);
            }
            let had = newsletter
                .set_image(kind, None)
                .map_err(|_| RemoveImageError::Deleted)?;
            if had.is_none() {
                return Ok(newsletter);
            }
            let audit = image_event(
                caller,
                AuditAction::NewsletterImageRemoved,
                &newsletter,
                kind,
            );
            match self
                .datastore
                .remove_image(&newsletter, kind, expected_standing(caller), &audit)
                .await
            {
                Ok(removed) => {
                    if let Some(removed) = removed {
                        self.discard(&removed).await;
                    }
                    return Ok(newsletter);
                }
                Err(ConfirmImageStoreError::StatusChanged) => {
                    standing_changed = false;
                    tracing::debug!("the newsletter changed while removing; looking again");
                }
                Err(ConfirmImageStoreError::StandingChanged) => {
                    standing_changed = true;
                    tracing::debug!("the publisher's standing changed while removing");
                }
                Err(ConfirmImageStoreError::NotPending) => {
                    return Err(anyhow::anyhow!("removing an image found a pending upload").into());
                }
                Err(ConfirmImageStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        if standing_changed {
            return Err(RemoveImageError::Forbidden);
        }
        Err(changed_concurrently().into())
    }

    fn image_url(&self, key: &ObjectKey) -> String {
        self.images.public_url(key)
    }

    #[tracing::instrument(name = "List newsletters for admins", skip_all)]
    async fn list_for_admins(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<Vec<Newsletter>, ListNewslettersError> {
        // Staff manage every Newsletter; a Publisher only their own.
        let owner = (!caller.account.role().is_staff()).then(|| caller.account.id());
        Ok(self
            .datastore
            .list_for_admins(owner.as_ref())
            .await?
            .into_iter()
            .filter(|newsletter| may_manage(caller, newsletter))
            .collect())
    }

    #[tracing::instrument(name = "Get newsletter for admins", skip_all)]
    async fn get_for_admins(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, GetNewsletterError> {
        self.find_managed(caller, id)
            .await?
            .ok_or(GetNewsletterError::NotFound)
    }

    #[tracing::instrument(name = "List published newsletters", skip_all)]
    async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
        self.datastore.list_published(page).await
    }

    #[tracing::instrument(name = "Get published newsletter", skip_all)]
    async fn get_published(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
        Ok(self
            .datastore
            .find(id)
            .await?
            .filter(|n| n.status() == NewsletterStatus::Published))
    }

    fn restore_window(&self) -> &RestoreWindow {
        &self.restore_window
    }
}

#[cfg(test)]
mod tests {
    use super::NewsletterService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::SessionId;
    use crate::domain::access::ports::dto::authenticated_account::{
        AuthenticatedAccount, PublisherStanding,
    };
    use crate::domain::access::values::{AccountStatus, ReviewStatus, Role};
    use crate::domain::audit::{AuditAction, AuditEvent, Resource};
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
    use crate::domain::newsletter::ports::dto::newsletter::{
        ConfirmImageError, CreateNewsletter, CreateNewsletterError, DeleteNewsletterError,
        GetNewsletterError, ImageUploadError, Page, PublishNewsletterError, RemoveImageError,
        RestoreNewsletterError, UnpublishError, UpdateNewsletter, UpdateNewsletterError,
    };
    use crate::domain::newsletter::ports::newsletter_datastore::{
        ConfirmImageStoreError, NewsletterDatastorePort, SaveNewsletterError,
        StartImageUploadStoreError, UpdateNewsletterStoreError,
    };
    use crate::domain::newsletter::ports::newsletter_images::{
        ImageInspection, ImageUpload, NewsletterImagesPort,
    };
    use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::image_content_type::ImageContentType;
    use crate::domain::newsletter::values::image_kind::ImageKind;
    use crate::domain::newsletter::values::image_size::ImageSize;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::object_key::ObjectKey;
    use crate::domain::newsletter::values::restore_window::RestoreWindow;
    use crate::domain::newsletter::values::slug::Slug;
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_matches, assert_none};
    use std::collections::HashMap;
    use std::num::NonZeroUsize;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct Stored {
        newsletter: Newsletter,
        purged: bool,
    }

    #[derive(Debug, Clone, PartialEq)]
    enum ImageStatus {
        Pending { expires_at: DateTime<Utc> },
        Current,
        Replaced,
    }

    #[derive(Debug, Clone)]
    struct StoredImage {
        newsletter: NewsletterId,
        kind: ImageKind,
        key: ObjectKey,
        status: ImageStatus,
    }

    #[derive(Debug, Default)]
    struct State {
        newsletters: Vec<Stored>,
        images: Vec<StoredImage>,
        audit: Vec<AuditEvent>,
        /// A competing write that lands just before the next write checks the stored Newsletter.
        before_next_update: Option<Newsletter>,
        /// The stored Review Status of each Publisher's Profile, which `update` re-checks a
        /// caller's [PublisherStanding] against. A Publisher with no entry has no Profile.
        standings: HashMap<AccountId, ReviewStatus>,
    }

    /// In-memory adapter for [NewsletterDatastorePort]: everything behind one lock, so each
    /// method is atomic, as a transaction is.
    #[derive(Debug, Clone, Default)]
    struct InMemoryNewsletterDatastore {
        state: Arc<Mutex<State>>,
    }

    impl InMemoryNewsletterDatastore {
        fn with_newsletter(&self, newsletter: Newsletter) {
            self.state.lock().unwrap().newsletters.push(Stored {
                newsletter,
                purged: false,
            });
        }

        /// Store the Review Status of `publisher`'s Profile.
        fn with_standing(&self, publisher: AccountId, review_status: ReviewStatus) {
            self.state
                .lock()
                .unwrap()
                .standings
                .insert(publisher, review_status);
        }

        /// Commit `newsletter` as a competing write just before the next `update`.
        fn before_next_update(&self, newsletter: Newsletter) {
            self.state.lock().unwrap().before_next_update = Some(newsletter);
        }

        fn audit(&self) -> Vec<AuditEvent> {
            self.state.lock().unwrap().audit.clone()
        }

        fn audit_actions(&self) -> Vec<AuditAction> {
            self.audit().iter().map(AuditEvent::action).collect()
        }

        fn image_statuses(&self, key: &ObjectKey) -> Vec<ImageStatus> {
            let state = self.state.lock().unwrap();
            state
                .images
                .iter()
                .filter(|i| &i.key == key)
                .map(|i| i.status.clone())
                .collect()
        }

        fn is_purged(&self, id: &NewsletterId) -> bool {
            let state = self.state.lock().unwrap();
            state
                .newsletters
                .iter()
                .find(|s| s.newsletter.id() == id)
                .is_some_and(|s| s.purged)
        }
    }

    fn is_purgeable(newsletter: &Newsletter, purgeable_before: DateTime<Utc>) -> bool {
        newsletter
            .deleted()
            .is_some_and(|deleted| deleted.at < purgeable_before)
    }

    impl State {
        /// Commit the competing write, if any, as a concurrent transaction would have.
        fn apply_competing_write(&mut self) {
            if let Some(competing) = self.before_next_update.take() {
                let slot = self
                    .newsletters
                    .iter_mut()
                    .find(|s| s.newsletter.id() == competing.id())
                    .expect("the competing write is for a stored newsletter");
                slot.newsletter = competing;
            }
        }

        /// Whether the Owner's stored Profile still has the standing the caller acted on, when
        /// one is expected.
        fn standing_holds(
            &self,
            newsletter: &Newsletter,
            expected_standing: Option<&PublisherStanding>,
        ) -> bool {
            expected_standing.is_none_or(|expected| {
                self.standings.get(newsletter.owner_id()) == Some(&expected.review_status)
            })
        }

        fn stored_is_deleted(&self, id: &NewsletterId) -> bool {
            self.live()
                .find(|n| n.id() == id)
                .is_none_or(|n| n.status() == NewsletterStatus::Deleted)
        }

        /// Make `key` the current image of `kind`, returning the key it replaced.
        fn set_current(
            &mut self,
            newsletter: &Newsletter,
            kind: ImageKind,
            key: Option<&ObjectKey>,
        ) -> Option<ObjectKey> {
            let mut replaced = None;
            for image in &mut self.images {
                if &image.newsletter == newsletter.id()
                    && image.kind == kind
                    && image.status == ImageStatus::Current
                {
                    image.status = ImageStatus::Replaced;
                    replaced = Some(image.key.clone());
                }
            }
            if let Some(key) = key {
                for image in &mut self.images {
                    if &image.key == key {
                        image.status = ImageStatus::Current;
                    }
                }
            }
            let slot = self
                .newsletters
                .iter_mut()
                .find(|s| s.newsletter.id() == newsletter.id())
                .expect("checked by the caller");
            slot.newsletter = newsletter.clone();
            replaced
        }

        fn live(&self) -> impl Iterator<Item = &Newsletter> {
            self.newsletters
                .iter()
                .filter(|s| !s.purged)
                .map(|s| &s.newsletter)
        }

        /// Whether a Newsletter other than `id` that would survive purging holds the name.
        fn name_taken(
            &self,
            id: &NewsletterId,
            name: &NewsletterName,
            purgeable_before: DateTime<Utc>,
        ) -> bool {
            self.live().any(|n| {
                n.id() != id && n.name().key() == name.key() && !is_purgeable(n, purgeable_before)
            })
        }

        fn purge_where(
            &mut self,
            claim: &AuditEvent,
            purgeable_before: DateTime<Utc>,
            collides: impl Fn(&Newsletter) -> bool,
        ) {
            let mut audit = Vec::new();
            for stored in &mut self.newsletters {
                let n = &stored.newsletter;
                if !stored.purged && is_purgeable(n, purgeable_before) && collides(n) {
                    stored.purged = true;
                    audit.push(
                        AuditEvent::at(
                            claim.occurred_at(),
                            claim.actor().clone(),
                            AuditAction::NewsletterPurged,
                            Resource::newsletter(n.id()),
                        )
                        // The fake stores no Subscriptions, so a purge closes none.
                        .with_detail("closed_subscriptions", "0"),
                    );
                }
            }
            self.audit.extend(audit);
        }
    }

    impl NewsletterDatastorePort for InMemoryNewsletterDatastore {
        async fn insert(
            &self,
            newsletter: &Newsletter,
            purgeable_before: DateTime<Utc>,
            expected_standing: Option<&PublisherStanding>,
            max_owned: Option<NonZeroUsize>,
            event: &AuditEvent,
        ) -> Result<Slug, SaveNewsletterError> {
            let mut state = self.state.lock().unwrap();
            // The Owner's Profile is checked first, as the real datastore locks it first.
            if !state.standing_holds(newsletter, expected_standing) {
                return Err(SaveNewsletterError::StandingChanged);
            }
            if let Some(max) = max_owned.filter(|_| expected_standing.is_some()) {
                let owned = state
                    .live()
                    .filter(|n| {
                        n.owner_id() == newsletter.owner_id() && !is_purgeable(n, purgeable_before)
                    })
                    .count();
                if owned >= max.get() {
                    return Err(SaveNewsletterError::LimitReached);
                }
            }
            if state.name_taken(newsletter.id(), newsletter.name(), purgeable_before) {
                return Err(SaveNewsletterError::NameTaken);
            }
            let key = newsletter.name().key();
            state.purge_where(event, purgeable_before, |n| n.name().key() == key);

            let mut slug = newsletter.slug().clone();
            let mut n = 1;
            loop {
                let held = slug.clone();
                state.purge_where(event, purgeable_before, |other| other.slug() == &held);
                if !state.live().any(|other| other.slug() == &slug) {
                    break;
                }
                n += 1;
                slug = newsletter.slug().with_suffix(n);
            }

            let stored = Newsletter::restore_from_storage(
                *newsletter.id(),
                newsletter.name().clone(),
                slug.clone(),
                newsletter.description().clone(),
                *newsletter.created_by(),
                *newsletter.owner_id(),
                newsletter.status(),
                newsletter.status_before_delete(),
                newsletter.published().copied(),
                newsletter.deleted().copied(),
                newsletter.icon().cloned(),
                newsletter.banner().cloned(),
            );
            state.newsletters.push(Stored {
                newsletter: stored,
                purged: false,
            });
            state.audit.push(event.clone());
            Ok(slug)
        }

        async fn update(
            &self,
            newsletter: &Newsletter,
            read_status: NewsletterStatus,
            expected_standing: Option<&PublisherStanding>,
            purgeable_before: DateTime<Utc>,
            event: &AuditEvent,
        ) -> Result<(), UpdateNewsletterStoreError> {
            let mut state = self.state.lock().unwrap();
            state.apply_competing_write();
            // The Owner's Profile is checked first, as the real datastore locks it first.
            if !state.standing_holds(newsletter, expected_standing) {
                return Err(UpdateNewsletterStoreError::StandingChanged);
            }
            let stored_status = state
                .live()
                .find(|n| n.id() == newsletter.id())
                .map(Newsletter::status);
            if stored_status != Some(read_status) {
                return Err(UpdateNewsletterStoreError::StatusChanged);
            }
            if state.name_taken(newsletter.id(), newsletter.name(), purgeable_before) {
                return Err(UpdateNewsletterStoreError::NameTaken);
            }
            let key = newsletter.name().key();
            state.purge_where(event, purgeable_before, |n| {
                n.id() != newsletter.id() && n.name().key() == key
            });
            let slot = state
                .newsletters
                .iter_mut()
                .find(|s| s.newsletter.id() == newsletter.id())
                .expect("checked above");
            slot.newsletter = newsletter.clone();
            state.audit.push(event.clone());
            Ok(())
        }

        async fn find(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.live().find(|n| n.id() == id).cloned())
        }

        async fn find_purged_owner(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<AccountId>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .newsletters
                .iter()
                .find(|s| s.purged && s.newsletter.id() == id)
                .map(|s| *s.newsletter.owner_id()))
        }

        async fn start_image_upload(
            &self,
            newsletter: &Newsletter,
            kind: ImageKind,
            key: &ObjectKey,
            expires_at: DateTime<Utc>,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<(), StartImageUploadStoreError> {
            let id = newsletter.id();
            let mut state = self.state.lock().unwrap();
            state.apply_competing_write();
            if !state.standing_holds(newsletter, expected_standing) {
                return Err(StartImageUploadStoreError::StandingChanged);
            }
            if state.stored_is_deleted(id) {
                return Err(StartImageUploadStoreError::Deleted);
            }
            state.images.push(StoredImage {
                newsletter: *id,
                kind,
                key: key.clone(),
                status: ImageStatus::Pending { expires_at },
            });
            state.audit.push(event.clone());
            Ok(())
        }

        async fn confirm_image(
            &self,
            newsletter: &Newsletter,
            kind: ImageKind,
            key: &ObjectKey,
            _size_bytes: u64,
            _content_type: ImageContentType,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<Option<ObjectKey>, ConfirmImageStoreError> {
            let mut state = self.state.lock().unwrap();
            state.apply_competing_write();
            if !state.standing_holds(newsletter, expected_standing) {
                return Err(ConfirmImageStoreError::StandingChanged);
            }
            let pending = state.images.iter().any(|i| {
                &i.newsletter == newsletter.id()
                    && i.kind == kind
                    && &i.key == key
                    && matches!(i.status, ImageStatus::Pending { expires_at } if expires_at > Utc::now())
            });
            if !pending {
                return Err(ConfirmImageStoreError::NotPending);
            }
            if state.stored_is_deleted(newsletter.id()) {
                return Err(ConfirmImageStoreError::StatusChanged);
            }
            let replaced = state.set_current(newsletter, kind, Some(key));
            state.audit.push(event.clone());
            Ok(replaced)
        }

        async fn remove_image(
            &self,
            newsletter: &Newsletter,
            kind: ImageKind,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<Option<ObjectKey>, ConfirmImageStoreError> {
            let mut state = self.state.lock().unwrap();
            state.apply_competing_write();
            if !state.standing_holds(newsletter, expected_standing) {
                return Err(ConfirmImageStoreError::StandingChanged);
            }
            if state.stored_is_deleted(newsletter.id()) {
                return Err(ConfirmImageStoreError::StatusChanged);
            }
            let removed = state.set_current(newsletter, kind, None);
            state.audit.push(event.clone());
            Ok(removed)
        }

        async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let mut published: Vec<Newsletter> = state
                .live()
                .filter(|n| n.status() == NewsletterStatus::Published)
                .cloned()
                .collect();
            published.sort_by_key(|n| std::cmp::Reverse(n.published().map(|p| p.at)));
            Ok(published
                .into_iter()
                .skip(page.offset() as usize)
                .take(page.per_page() as usize)
                .collect())
        }

        async fn list_for_admins(
            &self,
            owner: Option<&AccountId>,
        ) -> Result<Vec<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let mut all: Vec<Newsletter> = state
                .live()
                .filter(|n| owner.is_none_or(|owner| n.owner_id() == owner))
                .cloned()
                .collect();
            all.reverse();
            Ok(all)
        }
    }

    #[derive(Debug, Default)]
    struct ImagesState {
        objects: HashMap<ObjectKey, Vec<u8>>,
        issued: Vec<(NewsletterId, ImageKind, ImageContentType, ImageSize)>,
        deleted: Vec<ObjectKey>,
        inspected: Vec<ObjectKey>,
        fail_deletes: bool,
    }

    /// In-memory adapter for [NewsletterImagesPort]: "uploading" is [Self::put].
    #[derive(Debug, Clone)]
    struct InMemoryNewsletterImages {
        state: Arc<Mutex<ImagesState>>,
        expires_in: TimeDelta,
    }

    impl Default for InMemoryNewsletterImages {
        fn default() -> Self {
            Self {
                state: Arc::default(),
                expires_in: TimeDelta::minutes(15),
            }
        }
    }

    impl InMemoryNewsletterImages {
        /// Uploads it issues are already past their expiry.
        fn expired() -> Self {
            Self {
                expires_in: TimeDelta::minutes(-1),
                ..Self::default()
            }
        }

        /// Upload `bytes` under `key`, as a client would with the issued request.
        fn put(&self, key: &ObjectKey, bytes: Vec<u8>) {
            self.state
                .lock()
                .unwrap()
                .objects
                .insert(key.clone(), bytes);
        }

        fn fail_deletes(&self) {
            self.state.lock().unwrap().fail_deletes = true;
        }

        fn issued_count(&self) -> usize {
            self.state.lock().unwrap().issued.len()
        }

        fn issued(&self) -> Vec<(NewsletterId, ImageKind, ImageContentType, ImageSize)> {
            self.state.lock().unwrap().issued.clone()
        }

        fn deleted(&self) -> Vec<ObjectKey> {
            self.state.lock().unwrap().deleted.clone()
        }

        fn inspected(&self) -> Vec<ObjectKey> {
            self.state.lock().unwrap().inspected.clone()
        }

        fn has(&self, key: &ObjectKey) -> bool {
            self.state.lock().unwrap().objects.contains_key(key)
        }
    }

    impl NewsletterImagesPort for InMemoryNewsletterImages {
        async fn issue_upload(
            &self,
            newsletter: &NewsletterId,
            kind: ImageKind,
            content_type: ImageContentType,
            size: ImageSize,
        ) -> Result<ImageUpload, anyhow::Error> {
            self.state
                .lock()
                .unwrap()
                .issued
                .push((*newsletter, kind, content_type, size));
            let object_key = ObjectKey::upload(newsletter, kind, uuid::Uuid::new_v4());
            Ok(ImageUpload {
                url: format!("https://storage.test/{}", object_key.as_ref()),
                object_key,
                method: "PUT".to_string(),
                headers: vec![
                    (
                        "Content-Type".to_string(),
                        content_type.as_str().to_string(),
                    ),
                    ("Content-Length".to_string(), size.bytes().to_string()),
                ],
                expires_at: Utc::now() + self.expires_in,
            })
        }

        async fn inspect(
            &self,
            key: &ObjectKey,
            kind: ImageKind,
        ) -> Result<ImageInspection, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            state.inspected.push(key.clone());
            let Some(bytes) = state.objects.get(key) else {
                return Ok(ImageInspection::Missing);
            };
            let size_bytes = bytes.len() as u64;
            if size_bytes > kind.max_bytes() {
                return Ok(ImageInspection::TooLarge);
            }
            Ok(match ImageContentType::from_magic_bytes(bytes) {
                Some(content_type) => ImageInspection::Valid {
                    content_type,
                    size_bytes,
                },
                None => ImageInspection::NotAnImage,
            })
        }

        async fn delete(&self, key: &ObjectKey) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            if state.fail_deletes {
                anyhow::bail!("storage is down");
            }
            state.objects.remove(key);
            state.deleted.push(key.clone());
            Ok(())
        }

        fn public_url(&self, key: &ObjectKey) -> String {
            format!("https://cdn.test/{}", key.as_ref())
        }
    }

    struct Fixture {
        service: NewsletterService<InMemoryNewsletterDatastore, InMemoryNewsletterImages>,
        datastore: InMemoryNewsletterDatastore,
        images: InMemoryNewsletterImages,
        admin: AuthenticatedAccount,
    }

    fn fixture() -> Fixture {
        fixture_with_images(InMemoryNewsletterImages::default())
    }

    fn fixture_with_images(images: InMemoryNewsletterImages) -> Fixture {
        let datastore = InMemoryNewsletterDatastore::default();
        let window = RestoreWindow::from_days(30).unwrap();
        let account = Account::restore(
            AccountId::new(),
            EmailAddress::new("admin@example.com").unwrap(),
            Role::Admin,
            AccountStatus::Active,
        );
        Fixture {
            service: NewsletterService::new(
                datastore.clone(),
                images.clone(),
                window,
                NonZeroUsize::new(3).unwrap(),
            ),
            datastore,
            images,
            admin: AuthenticatedAccount {
                account,
                session_id: SessionId::new(),
                publisher: None,
            },
        }
    }

    /// A new Publisher whose Profile is stored with `review_status`, authenticated with that
    /// standing.
    fn publisher(f: &Fixture, review_status: ReviewStatus) -> AuthenticatedAccount {
        let account = Account::restore(
            AccountId::new(),
            EmailAddress::new("publisher@example.com").unwrap(),
            Role::Publisher,
            AccountStatus::Active,
        );
        f.datastore.with_standing(account.id(), review_status);
        AuthenticatedAccount {
            account,
            session_id: SessionId::new(),
            publisher: Some(PublisherStanding { review_status }),
        }
    }

    /// The same Publisher after their Review Status became `review_status`, as both the Profile
    /// and the next authentication see it.
    fn now_standing(
        f: &Fixture,
        caller: &AuthenticatedAccount,
        review_status: ReviewStatus,
    ) -> AuthenticatedAccount {
        f.datastore
            .with_standing(caller.account.id(), review_status);
        AuthenticatedAccount {
            publisher: Some(PublisherStanding { review_status }),
            ..caller.clone()
        }
    }

    async fn created_as(f: &Fixture, caller: &AuthenticatedAccount, raw_name: &str) -> Newsletter {
        f.service.create(caller, create(raw_name)).await.unwrap()
    }

    fn name(raw: &str) -> NewsletterName {
        NewsletterName::new(raw).unwrap()
    }

    fn create(raw_name: &str) -> CreateNewsletter {
        CreateNewsletter {
            name: name(raw_name),
            description: Description::new("Rust news").unwrap(),
        }
    }

    fn rename(raw_name: &str) -> UpdateNewsletter {
        UpdateNewsletter {
            name: Some(name(raw_name)),
            description: None,
        }
    }

    async fn created(f: &Fixture, raw_name: &str) -> Newsletter {
        f.service.create(&f.admin, create(raw_name)).await.unwrap()
    }

    /// A Newsletter stored as it would be after `deleted_at`, without going through the service.
    fn deleted_newsletter(raw_name: &str, deleted_at: DateTime<Utc>) -> Newsletter {
        let name = name(raw_name);
        let mut newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Gone").unwrap(),
            AccountId::new(),
        );
        newsletter.delete(AccountId::new(), deleted_at).unwrap();
        newsletter
    }

    fn published_newsletter(raw_name: &str, published_at: DateTime<Utc>) -> Newsletter {
        let name = name(raw_name);
        let mut newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Rust news").unwrap(),
            AccountId::new(),
        );
        newsletter.publish(AccountId::new(), published_at).unwrap();
        newsletter
    }

    #[tokio::test]
    async fn an_admin_creates_a_draft_with_an_audit_event() {
        let f = fixture();

        let newsletter = created(&f, "Weekly Rust").await;

        assert_eq!(newsletter.status(), NewsletterStatus::Draft);
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        assert_eq!(newsletter.created_by(), &f.admin.account.id());
        let stored = f.datastore.find(newsletter.id()).await.unwrap();
        assert_eq!(stored, Some(newsletter.clone()));
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::NewsletterCreated);
        assert_eq!(audit[0].actor(), &f.admin.actor());
        assert_eq!(audit[0].resource(), &Resource::newsletter(newsletter.id()));
    }

    #[tokio::test]
    async fn a_taken_name_is_name_taken_regardless_of_case() {
        let f = fixture();
        created(&f, "Weekly Rust").await;
        let other = created(&f, "Fortnightly Rust").await;
        let audit = f.datastore.audit().len();

        assert_matches!(
            f.service.create(&f.admin, create("WEEKLY rust")).await,
            Err(CreateNewsletterError::NameTaken)
        );
        assert_matches!(
            f.service
                .update(&f.admin, other.id(), rename("weekly RUST"))
                .await,
            Err(UpdateNewsletterError::NameTaken)
        );

        assert_eq!(f.datastore.audit().len(), audit);
    }

    #[tokio::test]
    async fn a_name_held_by_a_restorable_deleted_newsletter_is_taken() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f.service.create(&f.admin, create("Weekly Rust")).await;

        assert_matches!(result, Err(CreateNewsletterError::NameTaken));
        assert!(!f.datastore.is_purged(newsletter.id()));
    }

    #[tokio::test]
    async fn a_name_held_past_the_window_is_freed_and_the_old_newsletter_purged() {
        let f = fixture();
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());

        let newsletter = created(&f, "weekly rust").await;

        assert!(f.datastore.is_purged(old.id()));
        assert_eq!(f.datastore.find(old.id()).await.unwrap(), None);
        // The old Newsletter's Slug was freed with its name.
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        let audit = f.datastore.audit();
        let actions: Vec<_> = audit.iter().map(AuditEvent::action).collect();
        assert_eq!(
            actions,
            [
                AuditAction::NewsletterPurged,
                AuditAction::NewsletterCreated
            ]
        );
        assert_eq!(audit[0].actor(), &f.admin.actor());
        assert_eq!(audit[0].resource(), &Resource::newsletter(old.id()));
    }

    #[tokio::test]
    async fn slugs_collide_into_a_suffix() {
        let f = fixture();

        let first = created(&f, "Rust").await;
        let second = created(&f, "Rust!").await;
        let third = created(&f, "RUST?").await;

        assert_eq!(first.slug().as_ref(), "rust");
        assert_eq!(second.slug().as_ref(), "rust-2");
        assert_eq!(third.slug().as_ref(), "rust-3");
    }

    #[tokio::test]
    async fn publishing_makes_it_public_once() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        assert_none!(f.service.get_published(newsletter.id()).await.unwrap());

        let published = f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        let again = f.service.publish(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(published.status(), NewsletterStatus::Published);
        let stamp = published.published().unwrap();
        assert_eq!(stamp.by, f.admin.account.id());
        assert_eq!(again, published);
        assert_eq!(
            f.service.get_published(newsletter.id()).await.unwrap(),
            Some(published)
        );
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterPublished
            ]
        );
    }

    #[tokio::test]
    async fn publishing_a_deleted_newsletter_is_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f.service.publish(&f.admin, newsletter.id()).await;

        assert_matches!(result, Err(PublishNewsletterError::Deleted));
    }

    #[tokio::test]
    async fn renaming_keeps_the_slug() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        let renamed = f
            .service
            .update(&f.admin, newsletter.id(), rename("Fortnightly Rust"))
            .await
            .unwrap();

        assert_eq!(renamed.name().as_ref(), "Fortnightly Rust");
        assert_eq!(renamed.slug().as_ref(), "weekly-rust");
        assert_eq!(renamed.description(), newsletter.description());
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(renamed)
        );
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterUpdated
            ]
        );
    }

    #[tokio::test]
    async fn a_newsletter_can_be_renamed_in_letter_case_only() {
        let f = fixture();
        let newsletter = created(&f, "weekly rust").await;

        let renamed = f
            .service
            .update(&f.admin, newsletter.id(), rename("Weekly Rust"))
            .await
            .unwrap();

        assert_eq!(renamed.name().as_ref(), "Weekly Rust");
    }

    /// The details of the last Audit Event recorded, as `(key, value)` pairs in key order.
    fn last_details(f: &Fixture) -> Vec<(String, String)> {
        f.datastore
            .audit()
            .last()
            .expect("no audit event was recorded")
            .details()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    fn details(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[tokio::test]
    async fn a_rename_records_the_changed_field_and_the_old_and_new_name() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        f.service
            .update(&f.admin, newsletter.id(), rename("Fortnightly Rust"))
            .await
            .unwrap();

        assert_eq!(
            last_details(&f),
            details(&[
                ("fields", "name"),
                ("new_name", "Fortnightly Rust"),
                ("old_name", "Weekly Rust"),
            ])
        );
    }

    #[tokio::test]
    async fn a_description_edit_records_only_that_field() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        f.service
            .update(
                &f.admin,
                newsletter.id(),
                UpdateNewsletter {
                    // The same name is not a change.
                    name: Some(name("Weekly Rust")),
                    description: Some(Description::new("Rust news, weekly").unwrap()),
                },
            )
            .await
            .unwrap();

        assert_eq!(last_details(&f), details(&[("fields", "description")]));
    }

    #[tokio::test]
    async fn renaming_and_describing_records_both_fields() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        f.service
            .update(
                &f.admin,
                newsletter.id(),
                UpdateNewsletter {
                    name: Some(name("weekly rust")),
                    description: Some(Description::new("Rust news, weekly").unwrap()),
                },
            )
            .await
            .unwrap();

        assert_eq!(
            last_details(&f),
            details(&[
                ("fields", "name,description"),
                ("new_name", "weekly rust"),
                ("old_name", "Weekly Rust"),
            ])
        );
    }

    /// An empty PATCH, or one that repeats what is stored, writes nothing and records no Audit
    /// Event, so a no-op cannot be mistaken for a change.
    #[tokio::test]
    async fn an_update_that_changes_nothing_writes_nothing() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let unchanged = [
            UpdateNewsletter {
                name: None,
                description: None,
            },
            UpdateNewsletter {
                name: Some(name("Weekly Rust")),
                description: Some(newsletter.description().clone()),
            },
        ];

        for req in unchanged {
            let updated = f
                .service
                .update(&f.admin, newsletter.id(), req)
                .await
                .unwrap();

            assert_eq!(updated, newsletter);
        }
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(newsletter)
        );
    }

    #[tokio::test]
    async fn an_empty_update_of_a_deleted_newsletter_is_still_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f
            .service
            .update(
                &f.admin,
                newsletter.id(),
                UpdateNewsletter {
                    name: None,
                    description: None,
                },
            )
            .await;

        assert_matches!(result, Err(UpdateNewsletterError::Deleted));
    }

    #[tokio::test]
    async fn editing_a_deleted_newsletter_is_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f
            .service
            .update(&f.admin, newsletter.id(), rename("Other"))
            .await;

        assert_matches!(result, Err(UpdateNewsletterError::Deleted));
    }

    #[tokio::test]
    async fn deleting_records_who_and_when() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let before = Utc::now();

        let deleted = f.service.delete(&f.admin, newsletter.id()).await.unwrap();
        let again = f.service.delete(&f.admin, newsletter.id()).await;

        assert_eq!(deleted.status(), NewsletterStatus::Deleted);
        let Stamp { at, by } = *deleted.deleted().unwrap();
        assert_eq!(by, f.admin.account.id());
        assert!(before <= at && at <= Utc::now());
        assert_matches!(again, Err(DeleteNewsletterError::AlreadyDeleted));
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterDeleted
            ]
        );
    }

    #[tokio::test]
    async fn restoring_within_the_window_brings_it_back_published() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let restored = f.service.restore(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(restored.status(), NewsletterStatus::Published);
        assert_eq!(restored.deleted(), None);
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(restored)
        );
        assert_eq!(
            f.datastore.audit_actions().last(),
            Some(&AuditAction::NewsletterRestored)
        );
        assert_matches!(
            f.service.restore(&f.admin, newsletter.id()).await,
            Err(RestoreNewsletterError::NotDeleted)
        );
    }

    #[tokio::test]
    async fn restoring_after_the_window_is_permanently_deleted() {
        let f = fixture();
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());

        let result = f.service.restore(&f.admin, old.id()).await;

        assert_matches!(result, Err(RestoreNewsletterError::PermanentlyDeleted));
        assert!(f.datastore.audit().is_empty());
    }

    /// A purged Newsletter is hidden from every read, but Restore still says what happened to it.
    #[tokio::test]
    async fn restoring_a_purged_newsletter_is_permanently_deleted() {
        let f = fixture();
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());
        created(&f, "Weekly Rust").await;
        assert!(f.datastore.is_purged(old.id()));

        let result = f.service.restore(&f.admin, old.id()).await;

        assert_matches!(result, Err(RestoreNewsletterError::PermanentlyDeleted));
        assert_matches!(
            f.service.get_for_admins(&f.admin, old.id()).await,
            Err(GetNewsletterError::NotFound)
        );
    }

    #[tokio::test]
    async fn a_publish_raced_by_a_delete_answers_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let mut deleted = newsletter.clone();
        deleted.delete(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(deleted);

        let result = f.service.publish(&f.admin, newsletter.id()).await;

        assert_matches!(result, Err(PublishNewsletterError::Deleted));
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );
    }

    #[tokio::test]
    async fn a_delete_raced_by_a_publish_deletes_the_published_newsletter() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let mut published = newsletter.clone();
        published.publish(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(published);

        let deleted = f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(deleted.status(), NewsletterStatus::Deleted);
        assert!(deleted.published().is_some());
    }

    #[tokio::test]
    async fn only_published_newsletters_are_listed_publicly_newest_first() {
        let f = fixture();
        let now = Utc::now();
        let older = published_newsletter("Older", now - TimeDelta::days(2));
        let newer = published_newsletter("Newer", now - TimeDelta::days(1));
        let mut deleted = published_newsletter("Deleted", now - TimeDelta::hours(1));
        deleted.delete(AccountId::new(), now).unwrap();
        for newsletter in [older.clone(), newer.clone(), deleted] {
            f.datastore.with_newsletter(newsletter);
        }
        created(&f, "A Draft").await;

        let all = f
            .service
            .list_published(Page::new(1, 10).unwrap())
            .await
            .unwrap();
        let second = f
            .service
            .list_published(Page::new(2, 1).unwrap())
            .await
            .unwrap();

        assert_eq!(all, [newer, older.clone()]);
        assert_eq!(second, [older]);
    }

    #[tokio::test]
    async fn get_published_hides_drafts_and_deleted() {
        let f = fixture();
        let draft = created(&f, "A Draft").await;
        let gone = created(&f, "Gone").await;
        f.service.publish(&f.admin, gone.id()).await.unwrap();
        f.service.delete(&f.admin, gone.id()).await.unwrap();
        let live = created(&f, "Live").await;
        let live = f.service.publish(&f.admin, live.id()).await.unwrap();

        assert_none!(f.service.get_published(draft.id()).await.unwrap());
        assert_none!(f.service.get_published(gone.id()).await.unwrap());
        assert_none!(f.service.get_published(&NewsletterId::new()).await.unwrap());
        assert_eq!(
            f.service.get_published(live.id()).await.unwrap(),
            Some(live)
        );
    }

    #[tokio::test]
    async fn admins_see_every_newsletter_that_is_not_purged() {
        let f = fixture();
        let draft = created(&f, "A Draft").await;
        let gone = created(&f, "Gone").await;
        f.service.delete(&f.admin, gone.id()).await.unwrap();
        let purged = deleted_newsletter("Purged", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(purged.clone());
        created(&f, "Purged").await;

        let listed = f.service.list_for_admins(&f.admin).await.unwrap();

        let names: Vec<&str> = listed.iter().map(|n| n.name().as_ref()).collect();
        assert_eq!(names, ["Purged", "Gone", "A Draft"]);
        assert_eq!(
            f.service
                .get_for_admins(&f.admin, gone.id())
                .await
                .unwrap()
                .status(),
            NewsletterStatus::Deleted
        );
        assert_eq!(
            f.service
                .get_for_admins(&f.admin, draft.id())
                .await
                .unwrap(),
            draft
        );
    }

    #[tokio::test]
    async fn unknown_newsletters_are_not_found() {
        let f = fixture();
        let id = NewsletterId::new();

        assert_matches!(
            f.service.update(&f.admin, &id, rename("Other")).await,
            Err(UpdateNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.publish(&f.admin, &id).await,
            Err(PublishNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.delete(&f.admin, &id).await,
            Err(DeleteNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.restore(&f.admin, &id).await,
            Err(RestoreNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.unpublish(&f.admin, &id).await,
            Err(UnpublishError::NotFound)
        );
        assert_matches!(
            f.service.get_for_admins(&f.admin, &id).await,
            Err(GetNewsletterError::NotFound)
        );
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn the_service_reports_its_restore_window() {
        let f = fixture();

        assert_eq!(
            f.service.restore_window(),
            &RestoreWindow::from_days(30).unwrap()
        );
        // Listing is not an audited action.
        assert!(
            f.service
                .list_for_admins(&f.admin)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(f.datastore.audit().is_empty());
    }

    const PNG_BYTES: [u8; 12] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

    /// Start an upload for `kind`, and put a PNG under the key it was issued.
    async fn uploaded(f: &Fixture, newsletter: &Newsletter, kind: ImageKind) -> ObjectKey {
        let upload = f
            .service
            .start_image_upload(&f.admin, newsletter.id(), kind, ImageContentType::Png, 12)
            .await
            .unwrap();
        f.images.put(&upload.object_key, PNG_BYTES.to_vec());
        upload.object_key
    }

    #[tokio::test]
    async fn starting_an_upload_records_it_pending_with_an_audit_event() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        let upload = f
            .service
            .start_image_upload(
                &f.admin,
                newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                2_048,
            )
            .await
            .unwrap();

        assert!(
            upload
                .object_key
                .as_ref()
                .starts_with(&format!("newsletters/{}/icon/", newsletter.id().as_uuid()))
        );
        assert_eq!(upload.method, "PUT");
        let issued = f.images.issued();
        assert_eq!(issued.len(), 1);
        assert_eq!(
            (issued[0].0, issued[0].1, issued[0].2, issued[0].3.bytes()),
            (
                *newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                2_048
            )
        );
        assert_eq!(
            f.datastore.image_statuses(&upload.object_key),
            [ImageStatus::Pending {
                expires_at: upload.expires_at
            }]
        );
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterImageUploadStarted
            ]
        );
        // The Newsletter itself has no image until the upload is confirmed.
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_none!(stored.icon());
    }

    #[tokio::test]
    async fn an_upload_raced_by_a_delete_is_deleted_and_records_nothing() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let mut deleted = newsletter.clone();
        deleted.delete(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(deleted);

        let result = f
            .service
            .start_image_upload(
                &f.admin,
                newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                2_048,
            )
            .await;

        assert_matches!(result, Err(ImageUploadError::Deleted));
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );
        assert!(f.datastore.state.lock().unwrap().images.is_empty());
    }

    #[tokio::test]
    async fn an_icon_declared_over_one_mebibyte_is_too_large() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        let result = f
            .service
            .start_image_upload(
                &f.admin,
                newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                1_048_577,
            )
            .await;

        assert_matches!(result, Err(ImageUploadError::TooLarge));
        assert_eq!(f.images.issued_count(), 0);
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );

        // The same size is fine for a Banner, and an empty image is refused for either.
        assert!(
            f.service
                .start_image_upload(
                    &f.admin,
                    newsletter.id(),
                    ImageKind::Banner,
                    ImageContentType::Png,
                    1_048_577,
                )
                .await
                .is_ok()
        );
        assert_matches!(
            f.service
                .start_image_upload(
                    &f.admin,
                    newsletter.id(),
                    ImageKind::Banner,
                    ImageContentType::Png,
                    0,
                )
                .await,
            Err(ImageUploadError::Empty)
        );
    }

    #[tokio::test]
    async fn confirming_a_valid_upload_makes_it_current_and_deletes_the_previous_object() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let first = uploaded(&f, &newsletter, ImageKind::Icon).await;
        let confirmed = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, first.clone())
            .await
            .unwrap();
        assert_eq!(confirmed.icon(), Some(&first));
        assert!(f.images.deleted().is_empty());
        let second = uploaded(&f, &newsletter, ImageKind::Icon).await;

        let confirmed = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, second.clone())
            .await
            .unwrap();

        assert_eq!(confirmed.icon(), Some(&second));
        assert_eq!(f.images.deleted(), std::slice::from_ref(&first));
        assert!(!f.images.has(&first));
        assert!(f.images.has(&second));
        assert_eq!(f.datastore.image_statuses(&first), [ImageStatus::Replaced]);
        assert_eq!(f.datastore.image_statuses(&second), [ImageStatus::Current]);
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_eq!(stored.icon(), Some(&second));
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterImageUploadStarted,
                AuditAction::NewsletterImageChanged,
                AuditAction::NewsletterImageUploadStarted,
                AuditAction::NewsletterImageChanged,
            ]
        );
        for event in &f.datastore.audit()[1..] {
            assert_eq!(
                event.details().get("kind").map(String::as_str),
                Some("icon"),
                "{event:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_banner_event_records_its_kind() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Banner).await;
        assert_eq!(last_details(&f), details(&[("kind", "banner")]));

        f.service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Banner, key)
            .await
            .unwrap();

        assert_eq!(last_details(&f), details(&[("kind", "banner")]));
    }

    #[tokio::test]
    async fn confirming_an_html_file_is_invalid_and_deletes_it() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let upload = f
            .service
            .start_image_upload(
                &f.admin,
                newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                64,
            )
            .await
            .unwrap();
        // The client declared a PNG, but uploaded a web page.
        f.images.put(
            &upload.object_key,
            b"<!doctype html><script>alert(1)</script>".to_vec(),
        );

        let result = f
            .service
            .confirm_image(
                &f.admin,
                newsletter.id(),
                ImageKind::Icon,
                upload.object_key.clone(),
            )
            .await;

        assert_matches!(
            result,
            Err(ConfirmImageError::Invalid(reason))
                if reason == "file is not a PNG, JPEG or WebP image"
        );
        assert_eq!(f.images.deleted(), std::slice::from_ref(&upload.object_key));
        assert!(!f.images.has(&upload.object_key));
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_none!(stored.icon());
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterImageUploadStarted
            ]
        );
    }

    #[tokio::test]
    async fn confirming_an_oversized_upload_is_invalid_and_deletes_it() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;
        let mut bytes = PNG_BYTES.to_vec();
        bytes.resize(1_048_577, 0);
        f.images.put(&key, bytes);

        let result = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await;

        assert_matches!(
            result,
            Err(ConfirmImageError::Invalid(reason)) if reason == "image is larger than 1 MiB"
        );
        assert_eq!(f.images.deleted(), [key]);
    }

    #[tokio::test]
    async fn confirming_when_nothing_was_uploaded_is_invalid() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let upload = f
            .service
            .start_image_upload(
                &f.admin,
                newsletter.id(),
                ImageKind::Banner,
                ImageContentType::Png,
                64,
            )
            .await
            .unwrap();

        let result = f
            .service
            .confirm_image(
                &f.admin,
                newsletter.id(),
                ImageKind::Banner,
                upload.object_key,
            )
            .await;

        assert_matches!(
            result,
            Err(ConfirmImageError::Invalid(reason)) if reason == "upload not found"
        );
    }

    #[tokio::test]
    async fn confirming_an_unknown_key_is_not_pending() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        // A valid image under a key of this Newsletter that no upload was started for.
        let stray = ObjectKey::new(format!(
            "newsletters/{}/icon/{}",
            newsletter.id().as_uuid(),
            uuid::Uuid::new_v4()
        ))
        .unwrap();
        f.images.put(&stray, PNG_BYTES.to_vec());
        // And a key that is not this Newsletter's at all.
        let foreign = ObjectKey::new("somewhere/else".to_string()).unwrap();
        f.images.put(&foreign, PNG_BYTES.to_vec());

        for key in [stray, foreign] {
            let result = f
                .service
                .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
                .await;

            assert_matches!(result, Err(ConfirmImageError::NotPending));
            // It is not ours to delete.
            assert!(f.images.has(&key));
        }
        assert!(f.images.deleted().is_empty());
    }

    #[tokio::test]
    async fn keys_that_are_not_exactly_this_newsletters_upload_keys_are_never_inspected() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let other = created(&f, "Other Rust").await;
        let own = newsletter.id().as_uuid();
        let uuid = uuid::Uuid::new_v4();
        let keys = [
            // Traversal into another Newsletter's key.
            format!(
                "newsletters/{own}/icon/../../{}/icon/{uuid}",
                other.id().as_uuid()
            ),
            // Well formed, but another Newsletter's.
            format!("newsletters/{}/icon/{uuid}", other.id().as_uuid()),
            // Extra path, or not a canonical UUID.
            format!("newsletters/{own}/icon/{uuid}/more"),
            format!("newsletters/{own}/icon/{}", uuid.simple()),
            format!("newsletters/{own}/icon/"),
        ];

        for raw in keys {
            let key = ObjectKey::new(raw).unwrap();
            f.images.put(&key, b"<!doctype html>".to_vec());

            let result = f
                .service
                .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
                .await;

            assert_matches!(result, Err(ConfirmImageError::NotPending));
            assert!(f.images.has(&key));
        }
        assert!(f.images.inspected().is_empty());
        assert!(f.images.deleted().is_empty());
    }

    #[tokio::test]
    async fn an_upload_for_the_icon_cannot_be_confirmed_as_the_banner() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;

        let result = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Banner, key.clone())
            .await;

        assert_matches!(result, Err(ConfirmImageError::NotPending));
        assert!(f.images.has(&key));
    }

    #[tokio::test]
    async fn confirming_an_expired_upload_is_not_pending() {
        let f = fixture_with_images(InMemoryNewsletterImages::expired());
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;

        let result = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await;

        assert_matches!(result, Err(ConfirmImageError::NotPending));
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_none!(stored.icon());
    }

    #[tokio::test]
    async fn an_upload_cannot_be_confirmed_twice() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;
        f.service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await
            .unwrap();

        let result = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await;

        assert_matches!(result, Err(ConfirmImageError::NotPending));
        // The current image is not deleted by the second attempt.
        assert!(f.images.has(&key));
        assert!(f.images.deleted().is_empty());
    }

    #[tokio::test]
    async fn a_failed_delete_of_the_replaced_object_still_succeeds() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let first = uploaded(&f, &newsletter, ImageKind::Banner).await;
        f.service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Banner, first.clone())
            .await
            .unwrap();
        let second = uploaded(&f, &newsletter, ImageKind::Banner).await;
        f.images.fail_deletes();

        let confirmed = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Banner, second.clone())
            .await
            .unwrap();

        assert_eq!(confirmed.banner(), Some(&second));
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_eq!(stored.banner(), Some(&second));
        // The orphan stays behind, and the key was still reported as replaced.
        assert!(f.images.has(&first));
        assert_eq!(f.datastore.image_statuses(&first), [ImageStatus::Replaced]);
    }

    #[tokio::test]
    async fn removing_an_image_clears_it_and_deletes_the_object() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;
        f.service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await
            .unwrap();

        let removed = f
            .service
            .remove_image(&f.admin, newsletter.id(), ImageKind::Icon)
            .await
            .unwrap();

        assert_none!(removed.icon());
        let stored = f
            .service
            .get_for_admins(&f.admin, newsletter.id())
            .await
            .unwrap();
        assert_none!(stored.icon());
        assert_eq!(f.images.deleted(), std::slice::from_ref(&key));
        assert_eq!(f.datastore.image_statuses(&key), [ImageStatus::Replaced]);
        assert_eq!(
            f.datastore.audit_actions().last(),
            Some(&AuditAction::NewsletterImageRemoved)
        );
        assert_eq!(last_details(&f), details(&[("kind", "icon")]));
    }

    #[tokio::test]
    async fn removing_an_image_the_newsletter_does_not_have_changes_nothing() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        let result = f
            .service
            .remove_image(&f.admin, newsletter.id(), ImageKind::Banner)
            .await
            .unwrap();

        assert_none!(result.banner());
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );
        assert!(f.images.deleted().is_empty());
    }

    #[tokio::test]
    async fn images_of_a_deleted_newsletter_are_refused() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;
        let kept = uploaded(&f, &newsletter, ImageKind::Banner).await;
        f.service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Banner, kept.clone())
            .await
            .unwrap();
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();
        let audited = f.datastore.audit().len();
        let issued = f.images.issued_count();

        assert_matches!(
            f.service
                .start_image_upload(
                    &f.admin,
                    newsletter.id(),
                    ImageKind::Icon,
                    ImageContentType::Png,
                    64
                )
                .await,
            Err(ImageUploadError::Deleted)
        );
        assert_matches!(
            f.service
                .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
                .await,
            Err(ConfirmImageError::Deleted)
        );
        assert_matches!(
            f.service
                .remove_image(&f.admin, newsletter.id(), ImageKind::Banner)
                .await,
            Err(RemoveImageError::Deleted)
        );

        assert_eq!(f.datastore.audit().len(), audited);
        assert_eq!(f.images.issued_count(), issued);
        // Nothing was inspected or deleted on the way.
        assert!(f.images.deleted().is_empty());
        assert!(f.images.has(&key));
        assert!(f.images.has(&kept));
    }

    #[tokio::test]
    async fn a_confirm_raced_by_a_delete_answers_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let key = uploaded(&f, &newsletter, ImageKind::Icon).await;
        let mut deleted = newsletter.clone();
        deleted.delete(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(deleted);

        let result = f
            .service
            .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, key.clone())
            .await;

        assert_matches!(result, Err(ConfirmImageError::Deleted));
        assert_eq!(f.datastore.image_statuses(&key).len(), 1);
        assert!(matches!(
            f.datastore.image_statuses(&key).as_slice(),
            [ImageStatus::Pending { .. }]
        ));
        // The upload was valid, so it is kept: the Newsletter may be restored and retried.
        assert!(f.images.has(&key));
    }

    #[tokio::test]
    async fn image_operations_on_an_unknown_newsletter_are_not_found() {
        let f = fixture();
        let id = NewsletterId::new();
        let key = ObjectKey::new(format!("newsletters/{}/icon/x", id.as_uuid())).unwrap();
        f.images.put(&key, b"<html>".to_vec());

        assert_matches!(
            f.service
                .start_image_upload(&f.admin, &id, ImageKind::Icon, ImageContentType::Png, 64)
                .await,
            Err(ImageUploadError::NotFound)
        );
        assert_matches!(
            f.service
                .confirm_image(&f.admin, &id, ImageKind::Icon, key.clone())
                .await,
            Err(ConfirmImageError::NotFound)
        );
        assert_matches!(
            f.service.remove_image(&f.admin, &id, ImageKind::Icon).await,
            Err(RemoveImageError::NotFound)
        );
        assert!(f.images.deleted().is_empty());
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn the_service_reports_image_urls_through_the_port() {
        let f = fixture();
        let key = ObjectKey::new("newsletters/a/icon/b".to_string()).unwrap();

        assert_eq!(
            f.service.image_url(&key),
            "https://cdn.test/newsletters/a/icon/b"
        );
    }

    // ---- unpublish ----

    #[tokio::test]
    async fn unpublishing_a_published_newsletter_keeps_it_and_hides_it() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let published = f.service.publish(&f.admin, newsletter.id()).await.unwrap();

        let unpublished = f
            .service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();

        assert_eq!(unpublished.status(), NewsletterStatus::Unpublished);
        assert_eq!(unpublished.published(), published.published());
        assert_eq!(
            f.service
                .get_for_admins(&f.admin, newsletter.id())
                .await
                .unwrap(),
            unpublished
        );
        assert_none!(f.service.get_published(newsletter.id()).await.unwrap());
        assert!(
            f.service
                .list_published(Page::new(1, 10).unwrap())
                .await
                .unwrap()
                .is_empty()
        );
        let audit = f.datastore.audit();
        let last = audit.last().unwrap();
        assert_eq!(last.action(), AuditAction::NewsletterUnpublished);
        assert_eq!(last.actor(), &f.admin.actor());
        assert_eq!(last.resource(), &Resource::newsletter(newsletter.id()));
        assert!(last.details().is_empty());
    }

    #[tokio::test]
    async fn unpublishing_twice_is_already_unpublished() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        let first = f
            .service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();
        let audit = f.datastore.audit().len();

        let again = f
            .service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();

        assert_eq!(again, first);
        assert_eq!(f.datastore.audit().len(), audit);
    }

    #[tokio::test]
    async fn unpublishing_a_draft_is_refused() {
        let f = fixture();
        let draft = created(&f, "A Draft").await;
        let gone = created(&f, "Gone").await;
        f.service.publish(&f.admin, gone.id()).await.unwrap();
        f.service.delete(&f.admin, gone.id()).await.unwrap();
        let audit = f.datastore.audit().len();

        assert_matches!(
            f.service.unpublish(&f.admin, draft.id()).await,
            Err(UnpublishError::NotPublished)
        );
        assert_matches!(
            f.service.unpublish(&f.admin, gone.id()).await,
            Err(UnpublishError::NotPublished)
        );

        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(
            f.datastore
                .find(draft.id())
                .await
                .unwrap()
                .unwrap()
                .status(),
            NewsletterStatus::Draft
        );
    }

    #[tokio::test]
    async fn republishing_reports_republish() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        assert!(last_details(&f).is_empty());
        f.service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();

        let republished = f.service.publish(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(republished.status(), NewsletterStatus::Published);
        assert_eq!(
            f.datastore.audit_actions().last(),
            Some(&AuditAction::NewsletterPublished)
        );
        assert_eq!(last_details(&f), details(&[("republish", "true")]));
        assert_eq!(
            f.service.get_published(newsletter.id()).await.unwrap(),
            Some(republished)
        );
    }

    #[tokio::test]
    async fn restoring_an_unpublished_newsletter_returns_it_unpublished() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        f.service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();
        let deleted = f.service.delete(&f.admin, newsletter.id()).await.unwrap();
        assert_eq!(
            deleted.status_before_delete(),
            Some(NewsletterStatus::Unpublished)
        );

        let restored = f.service.restore(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(restored.status(), NewsletterStatus::Unpublished);
        assert_eq!(restored.status_before_delete(), None);
        assert_none!(f.service.get_published(newsletter.id()).await.unwrap());
    }

    // ---- ownership and permissions ----

    #[tokio::test]
    async fn a_publisher_creates_newsletters_they_own() {
        let f = fixture();
        let publisher = publisher(&f, ReviewStatus::Verified);

        let newsletter = created_as(&f, &publisher, "Weekly Rust").await;

        assert_eq!(newsletter.owner_id(), &publisher.account.id());
        assert_eq!(newsletter.created_by(), &publisher.account.id());
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(newsletter)
        );
        assert_eq!(f.datastore.audit()[0].actor(), &publisher.actor());
    }

    #[tokio::test]
    async fn a_publisher_cannot_see_another_publishers_newsletter() {
        let f = fixture();
        let alice = publisher(&f, ReviewStatus::Verified);
        let bob = publisher(&f, ReviewStatus::Verified);
        let live = created_as(&f, &alice, "Weekly Rust").await;
        f.service.publish(&alice, live.id()).await.unwrap();
        let gone = created_as(&f, &alice, "Gone").await;
        f.service.delete(&alice, gone.id()).await.unwrap();
        let key = ObjectKey::upload(live.id(), ImageKind::Icon, uuid::Uuid::new_v4());
        f.images.put(&key, PNG_BYTES.to_vec());
        let audit = f.datastore.audit().len();
        let missing = NewsletterId::new();

        // Bob gets the same answer for Alice's Newsletters as for one that does not exist.
        for id in [live.id(), gone.id(), &missing] {
            assert_matches!(
                f.service.get_for_admins(&bob, id).await,
                Err(GetNewsletterError::NotFound)
            );
            assert_matches!(
                f.service.update(&bob, id, rename("Mine Now")).await,
                Err(UpdateNewsletterError::NotFound)
            );
            assert_matches!(
                f.service.publish(&bob, id).await,
                Err(PublishNewsletterError::NotFound)
            );
            assert_matches!(
                f.service.unpublish(&bob, id).await,
                Err(UnpublishError::NotFound)
            );
            assert_matches!(
                f.service.delete(&bob, id).await,
                Err(DeleteNewsletterError::NotFound)
            );
            assert_matches!(
                f.service.restore(&bob, id).await,
                Err(RestoreNewsletterError::NotFound)
            );
            assert_matches!(
                f.service
                    .start_image_upload(&bob, id, ImageKind::Icon, ImageContentType::Png, 12)
                    .await,
                Err(ImageUploadError::NotFound)
            );
            assert_matches!(
                f.service
                    .confirm_image(&bob, id, ImageKind::Icon, key.clone())
                    .await,
                Err(ConfirmImageError::NotFound)
            );
            assert_matches!(
                f.service.remove_image(&bob, id, ImageKind::Icon).await,
                Err(RemoveImageError::NotFound)
            );
        }

        assert!(f.service.list_for_admins(&bob).await.unwrap().is_empty());
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(f.images.issued_count(), 0);
        assert!(f.images.inspected().is_empty());
        assert_eq!(
            f.datastore.find(live.id()).await.unwrap().unwrap().status(),
            NewsletterStatus::Published
        );
    }

    /// The purge worker purges on a timer, so what a Publisher is told about their own Newsletter
    /// must not depend on whether it has run.
    #[tokio::test]
    async fn a_publisher_is_told_their_own_purged_newsletter_is_permanently_deleted() {
        let f = fixture();
        let bob = publisher(&f, ReviewStatus::Verified);
        let mut old = created_as(&f, &bob, "Weekly Rust").await;
        old.delete(bob.account.id(), Utc::now() - TimeDelta::days(31))
            .unwrap();
        for stored in &mut f.datastore.state.lock().unwrap().newsletters {
            stored.newsletter = old.clone();
            stored.purged = true;
        }

        assert_matches!(
            f.service.restore(&bob, old.id()).await,
            Err(RestoreNewsletterError::PermanentlyDeleted)
        );
    }

    #[tokio::test]
    async fn a_purged_newsletter_of_someone_else_is_not_found_for_a_publisher() {
        let f = fixture();
        let bob = publisher(&f, ReviewStatus::Verified);
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());
        created(&f, "Weekly Rust").await;
        assert!(f.datastore.is_purged(old.id()));

        assert_matches!(
            f.service.restore(&bob, old.id()).await,
            Err(RestoreNewsletterError::NotFound)
        );
    }

    #[tokio::test]
    async fn an_admin_manages_a_publishers_newsletter() {
        let f = fixture();
        let publisher = publisher(&f, ReviewStatus::NotSubmitted);
        let newsletter = created_as(&f, &publisher, "Weekly Rust").await;

        let renamed = f
            .service
            .update(&f.admin, newsletter.id(), rename("Fortnightly Rust"))
            .await
            .unwrap();
        let published = f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        let unpublished = f
            .service
            .unpublish(&f.admin, newsletter.id())
            .await
            .unwrap();
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();
        let restored = f.service.restore(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(renamed.name().as_ref(), "Fortnightly Rust");
        assert_eq!(published.status(), NewsletterStatus::Published);
        assert_eq!(unpublished.status(), NewsletterStatus::Unpublished);
        assert_eq!(restored.status(), NewsletterStatus::Published);
        // Ownership never changes, whoever manages it.
        assert_eq!(restored.owner_id(), &publisher.account.id());
        assert_eq!(restored.created_by(), &publisher.account.id());
        assert!(
            f.service
                .list_for_admins(&f.admin)
                .await
                .unwrap()
                .contains(&restored)
        );
    }

    #[tokio::test]
    async fn a_publisher_lists_only_their_own_newsletters() {
        let f = fixture();
        let alice = publisher(&f, ReviewStatus::Verified);
        let bob = publisher(&f, ReviewStatus::Verified);
        created_as(&f, &alice, "First").await;
        created_as(&f, &bob, "Bobs").await;
        let second = created_as(&f, &alice, "Second").await;
        f.service.delete(&alice, second.id()).await.unwrap();
        created(&f, "The Admins").await;

        let alices = f.service.list_for_admins(&alice).await.unwrap();
        let everyone = f.service.list_for_admins(&f.admin).await.unwrap();

        let names = |list: &[Newsletter]| -> Vec<String> {
            list.iter().map(|n| n.name().as_ref().to_string()).collect()
        };
        assert_eq!(names(&alices), ["Second", "First"]);
        assert_eq!(names(&everyone), ["The Admins", "Second", "Bobs", "First"]);
    }

    #[tokio::test]
    async fn an_unreviewed_publisher_creates_drafts_but_cannot_publish() {
        for review_status in [ReviewStatus::NotSubmitted, ReviewStatus::AwaitingReview] {
            let f = fixture();
            let publisher = publisher(&f, review_status);

            let draft = created_as(&f, &publisher, "Weekly Rust").await;
            let renamed = f
                .service
                .update(&publisher, draft.id(), rename("Fortnightly Rust"))
                .await
                .unwrap();
            let published = f.service.publish(&publisher, draft.id()).await;
            let deleted = f.service.delete(&publisher, draft.id()).await.unwrap();
            let restored = f.service.restore(&publisher, draft.id()).await.unwrap();

            assert_eq!(draft.status(), NewsletterStatus::Draft);
            assert_eq!(renamed.name().as_ref(), "Fortnightly Rust");
            assert_matches!(published, Err(PublishNewsletterError::Forbidden));
            assert_eq!(deleted.status(), NewsletterStatus::Deleted);
            assert_eq!(restored.status(), NewsletterStatus::Draft);

            // One an Admin published for them they may take down, since taking content down is
            // always safe, but not put back up.
            f.service.publish(&f.admin, draft.id()).await.unwrap();
            let unpublished = f.service.unpublish(&publisher, draft.id()).await.unwrap();
            let republished = f.service.publish(&publisher, draft.id()).await;
            assert_eq!(unpublished.status(), NewsletterStatus::Unpublished);
            assert_matches!(republished, Err(PublishNewsletterError::Forbidden));
            assert_eq!(
                f.datastore
                    .find(draft.id())
                    .await
                    .unwrap()
                    .unwrap()
                    .status(),
                NewsletterStatus::Unpublished
            );
            assert_eq!(
                f.datastore.audit().last().unwrap().actor(),
                &publisher.actor()
            );
        }
    }

    /// Restoring returns a Newsletter to the status it had, so bringing back one that was live
    /// is publishing it.
    #[tokio::test]
    async fn a_publisher_who_may_not_publish_cannot_restore_a_live_newsletter() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let newsletter = created_as(&f, &verified, "Weekly Rust").await;
        f.service.publish(&verified, newsletter.id()).await.unwrap();
        f.service.delete(&verified, newsletter.id()).await.unwrap();
        let rejected = now_standing(&f, &verified, ReviewStatus::Rejected);

        let result = f.service.restore(&rejected, newsletter.id()).await;

        assert_matches!(result, Err(RestoreNewsletterError::NotVerified));
        assert_eq!(
            result.unwrap_err().to_string(),
            "your publisher profile must be verified first"
        );
        assert_eq!(
            f.datastore
                .find(newsletter.id())
                .await
                .unwrap()
                .unwrap()
                .status(),
            NewsletterStatus::Deleted
        );
    }

    #[tokio::test]
    async fn a_re_review_publisher_may_unpublish_but_not_republish() {
        for review_status in [ReviewStatus::AwaitingReReview, ReviewStatus::Rejected] {
            let f = fixture();
            let verified = publisher(&f, ReviewStatus::Verified);
            let newsletter = created_as(&f, &verified, "Weekly Rust").await;
            let other = created_as(&f, &verified, "Another").await;
            f.service.publish(&verified, newsletter.id()).await.unwrap();
            let caller = now_standing(&f, &verified, review_status);

            let unpublished = f.service.unpublish(&caller, newsletter.id()).await.unwrap();
            let republished = f.service.publish(&caller, newsletter.id()).await;
            let published = f.service.publish(&caller, other.id()).await;

            assert_eq!(unpublished.status(), NewsletterStatus::Unpublished);
            assert_matches!(republished, Err(PublishNewsletterError::Forbidden));
            assert_matches!(published, Err(PublishNewsletterError::Forbidden));
            assert_eq!(
                f.datastore
                    .find(newsletter.id())
                    .await
                    .unwrap()
                    .unwrap()
                    .status(),
                NewsletterStatus::Unpublished
            );
            assert_eq!(f.datastore.audit().last().unwrap().actor(), &caller.actor());
        }
    }

    #[tokio::test]
    async fn a_suspended_publisher_cannot_write() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let live = created_as(&f, &verified, "Weekly Rust").await;
        let live = f.service.publish(&verified, live.id()).await.unwrap();
        let gone = created_as(&f, &verified, "Gone").await;
        f.service.delete(&verified, gone.id()).await.unwrap();
        let key = ObjectKey::upload(live.id(), ImageKind::Icon, uuid::Uuid::new_v4());
        f.images.put(&key, PNG_BYTES.to_vec());
        let suspended = now_standing(&f, &verified, ReviewStatus::Suspended);
        let audit = f.datastore.audit().len();

        assert_matches!(
            f.service.create(&suspended, create("Another")).await,
            Err(CreateNewsletterError::Forbidden)
        );
        assert_matches!(
            f.service
                .update(&suspended, live.id(), rename("Renamed"))
                .await,
            Err(UpdateNewsletterError::Forbidden)
        );
        assert_matches!(
            f.service.publish(&suspended, live.id()).await,
            Err(PublishNewsletterError::Forbidden)
        );
        let unpublished = f.service.unpublish(&suspended, live.id()).await;
        assert_matches!(unpublished, Err(UnpublishError::Forbidden));
        assert_eq!(
            unpublished.unwrap_err().to_string(),
            "your publisher profile does not allow changes"
        );
        assert_matches!(
            f.service.delete(&suspended, live.id()).await,
            Err(DeleteNewsletterError::Forbidden)
        );
        let restored = f.service.restore(&suspended, gone.id()).await;
        assert_matches!(restored, Err(RestoreNewsletterError::Forbidden));
        assert_eq!(
            restored.unwrap_err().to_string(),
            "your publisher profile does not allow changes"
        );
        assert_matches!(
            f.service
                .start_image_upload(
                    &suspended,
                    live.id(),
                    ImageKind::Icon,
                    ImageContentType::Png,
                    12
                )
                .await,
            Err(ImageUploadError::Forbidden)
        );
        assert_matches!(
            f.service
                .confirm_image(&suspended, live.id(), ImageKind::Icon, key.clone())
                .await,
            Err(ConfirmImageError::Forbidden)
        );
        assert_matches!(
            f.service
                .remove_image(&suspended, live.id(), ImageKind::Icon)
                .await,
            Err(RemoveImageError::Forbidden)
        );

        // They may still read.
        assert_eq!(
            f.service
                .get_for_admins(&suspended, live.id())
                .await
                .unwrap(),
            live
        );
        assert_eq!(
            f.service.list_for_admins(&suspended).await.unwrap().len(),
            2
        );
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(f.images.issued_count(), 0);
        assert!(f.images.inspected().is_empty());
    }

    #[tokio::test]
    async fn a_publisher_without_a_known_standing_may_only_read() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let newsletter = created_as(&f, &verified, "Weekly Rust").await;
        let unknown = AuthenticatedAccount {
            publisher: None,
            ..verified.clone()
        };

        assert_matches!(
            f.service.create(&unknown, create("Another")).await,
            Err(CreateNewsletterError::Forbidden)
        );
        assert_matches!(
            f.service.publish(&unknown, newsletter.id()).await,
            Err(PublishNewsletterError::Forbidden)
        );
        assert_eq!(
            f.service
                .get_for_admins(&unknown, newsletter.id())
                .await
                .unwrap(),
            newsletter
        );
    }

    #[tokio::test]
    async fn a_publish_whose_standing_changed_is_forbidden() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let draft = created_as(&f, &verified, "Weekly Rust").await;
        let live = created_as(&f, &verified, "Live").await;
        f.service.publish(&verified, live.id()).await.unwrap();
        // An Admin suspends them after this request was authenticated as Verified.
        f.datastore
            .with_standing(verified.account.id(), ReviewStatus::Suspended);
        let audit = f.datastore.audit().len();

        let published = f.service.publish(&verified, draft.id()).await;
        let unpublished = f.service.unpublish(&verified, live.id()).await;

        assert_matches!(published, Err(PublishNewsletterError::Forbidden));
        assert_matches!(unpublished, Err(UnpublishError::Forbidden));
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(
            f.datastore
                .find(draft.id())
                .await
                .unwrap()
                .unwrap()
                .status(),
            NewsletterStatus::Draft
        );
        assert_eq!(
            f.datastore.find(live.id()).await.unwrap().unwrap().status(),
            NewsletterStatus::Published
        );
    }

    #[tokio::test]
    async fn an_edit_or_delete_whose_standing_changed_is_forbidden() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let newsletter = created_as(&f, &verified, "Weekly Rust").await;
        // An Admin suspends them after this request was authenticated as Verified.
        f.datastore
            .with_standing(verified.account.id(), ReviewStatus::Suspended);
        let audit = f.datastore.audit().len();

        let updated = f
            .service
            .update(&verified, newsletter.id(), rename("Renamed"))
            .await;
        let deleted = f.service.delete(&verified, newsletter.id()).await;

        assert_matches!(updated, Err(UpdateNewsletterError::Forbidden));
        assert_matches!(deleted, Err(DeleteNewsletterError::Forbidden));
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap().unwrap(),
            newsletter
        );
    }

    #[tokio::test]
    async fn a_restore_that_does_not_go_live_whose_standing_changed_is_forbidden() {
        for unpublish in [false, true] {
            let f = fixture();
            let verified = publisher(&f, ReviewStatus::Verified);
            let newsletter = created_as(&f, &verified, "Weekly Rust").await;
            if unpublish {
                f.service.publish(&verified, newsletter.id()).await.unwrap();
                f.service
                    .unpublish(&verified, newsletter.id())
                    .await
                    .unwrap();
            }
            f.service.delete(&verified, newsletter.id()).await.unwrap();
            // An Admin suspends them after this request was authenticated as Verified.
            f.datastore
                .with_standing(verified.account.id(), ReviewStatus::Suspended);
            let audit = f.datastore.audit().len();

            let restored = f.service.restore(&verified, newsletter.id()).await;

            assert_matches!(restored, Err(RestoreNewsletterError::Forbidden));
            assert_eq!(f.datastore.audit().len(), audit);
            assert_eq!(
                f.datastore
                    .find(newsletter.id())
                    .await
                    .unwrap()
                    .unwrap()
                    .status(),
                NewsletterStatus::Deleted
            );
        }
    }

    #[tokio::test]
    async fn image_writes_whose_standing_changed_are_forbidden() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let newsletter = created_as(&f, &verified, "Weekly Rust").await;
        // The Banner is current; an Icon upload is pending.
        let banner = uploaded(&f, &newsletter, ImageKind::Banner).await;
        let newsletter = f
            .service
            .confirm_image(
                &verified,
                newsletter.id(),
                ImageKind::Banner,
                banner.clone(),
            )
            .await
            .unwrap();
        let icon = uploaded(&f, &newsletter, ImageKind::Icon).await;
        // An Admin suspends them after this request was authenticated as Verified.
        f.datastore
            .with_standing(verified.account.id(), ReviewStatus::Suspended);
        let audit = f.datastore.audit().len();

        let started = f
            .service
            .start_image_upload(
                &verified,
                newsletter.id(),
                ImageKind::Icon,
                ImageContentType::Png,
                12,
            )
            .await;
        let confirmed = f
            .service
            .confirm_image(&verified, newsletter.id(), ImageKind::Icon, icon.clone())
            .await;
        let removed = f
            .service
            .remove_image(&verified, newsletter.id(), ImageKind::Banner)
            .await;

        assert_matches!(started, Err(ImageUploadError::Forbidden));
        assert_matches!(confirmed, Err(ConfirmImageError::Forbidden));
        assert_matches!(removed, Err(RemoveImageError::Forbidden));
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(f.datastore.image_statuses(&banner), [ImageStatus::Current]);
        assert_matches!(
            f.datastore.image_statuses(&icon).as_slice(),
            [ImageStatus::Pending { .. }]
        );
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap().unwrap(),
            newsletter
        );
        assert!(f.images.deleted().is_empty());
    }

    #[tokio::test]
    async fn only_a_reviewed_publisher_uploads_images_but_anyone_who_may_write_removes_them() {
        for review_status in [
            ReviewStatus::NotSubmitted,
            ReviewStatus::AwaitingReview,
            ReviewStatus::Rejected,
        ] {
            let f = fixture();
            let unreviewed = publisher(&f, review_status);
            let newsletter = created_as(&f, &unreviewed, "Weekly Rust").await;
            // An Admin gave it an Icon, and started a Banner upload for them.
            let icon = uploaded(&f, &newsletter, ImageKind::Icon).await;
            f.service
                .confirm_image(&f.admin, newsletter.id(), ImageKind::Icon, icon.clone())
                .await
                .unwrap();
            let banner = uploaded(&f, &newsletter, ImageKind::Banner).await;
            let audit = f.datastore.audit().len();
            let issued = f.images.issued_count();

            let started = f
                .service
                .start_image_upload(
                    &unreviewed,
                    newsletter.id(),
                    ImageKind::Icon,
                    ImageContentType::Png,
                    12,
                )
                .await;
            let confirmed = f
                .service
                .confirm_image(
                    &unreviewed,
                    newsletter.id(),
                    ImageKind::Banner,
                    banner.clone(),
                )
                .await;

            assert_matches!(started, Err(ImageUploadError::NotReviewed));
            assert_eq!(
                started.unwrap_err().to_string(),
                "your publisher profile must be reviewed before you can upload images"
            );
            assert_matches!(confirmed, Err(ConfirmImageError::NotReviewed));
            assert_eq!(f.datastore.audit().len(), audit, "{review_status:?}");
            assert_eq!(f.images.issued_count(), issued);
            assert!(!f.images.inspected().contains(&banner));
            assert_matches!(
                f.datastore.image_statuses(&banner).as_slice(),
                [ImageStatus::Pending { .. }]
            );

            // Removing is cleaning up, so they may.
            let removed = f
                .service
                .remove_image(&unreviewed, newsletter.id(), ImageKind::Icon)
                .await
                .unwrap();
            assert_none!(removed.icon());
        }
    }

    #[tokio::test]
    async fn a_reviewed_publisher_uploads_images() {
        for review_status in [ReviewStatus::Verified, ReviewStatus::AwaitingReReview] {
            let f = fixture();
            let reviewed = publisher(&f, review_status);
            let newsletter = created_as(&f, &reviewed, "Weekly Rust").await;

            let upload = f
                .service
                .start_image_upload(
                    &reviewed,
                    newsletter.id(),
                    ImageKind::Icon,
                    ImageContentType::Png,
                    12,
                )
                .await
                .unwrap();
            f.images.put(&upload.object_key, PNG_BYTES.to_vec());
            let confirmed = f
                .service
                .confirm_image(
                    &reviewed,
                    newsletter.id(),
                    ImageKind::Icon,
                    upload.object_key.clone(),
                )
                .await
                .unwrap();

            assert_eq!(
                confirmed.icon(),
                Some(&upload.object_key),
                "{review_status:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_unreviewed_publisher_creates_at_most_the_cap_of_newsletters() {
        for review_status in [
            ReviewStatus::NotSubmitted,
            ReviewStatus::AwaitingReview,
            ReviewStatus::Rejected,
        ] {
            let f = fixture();
            let unreviewed = publisher(&f, review_status);
            let draft = created_as(&f, &unreviewed, "One").await;
            let gone = created_as(&f, &unreviewed, "Two").await;
            created_as(&f, &unreviewed, "Three").await;
            // A Draft and a restorable Deleted Newsletter both count.
            f.service.delete(&unreviewed, gone.id()).await.unwrap();
            let audit = f.datastore.audit().len();

            let refused = f.service.create(&unreviewed, create("Four")).await;

            assert_matches!(refused, Err(CreateNewsletterError::LimitReached));
            assert_eq!(
                refused.unwrap_err().to_string(),
                "your publisher profile must be reviewed before you can create more newsletters"
            );
            assert_eq!(f.datastore.audit().len(), audit, "{review_status:?}");
            assert_eq!(
                f.service.list_for_admins(&unreviewed).await.unwrap().len(),
                3
            );
            assert_eq!(draft.owner_id(), &unreviewed.account.id());
        }
    }

    #[tokio::test]
    async fn reviewed_publishers_and_staff_are_not_capped() {
        for review_status in [ReviewStatus::Verified, ReviewStatus::AwaitingReReview] {
            let f = fixture();
            let reviewed = publisher(&f, review_status);
            for n in 0..4 {
                created_as(&f, &reviewed, &format!("Reviewed {n}")).await;
            }
            assert_eq!(f.service.list_for_admins(&reviewed).await.unwrap().len(), 4);
        }
        let f = fixture();
        for n in 0..4 {
            created(&f, &format!("Staff {n}")).await;
        }
        assert_eq!(f.service.list_for_admins(&f.admin).await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn a_create_whose_standing_changed_is_forbidden() {
        let f = fixture();
        let unreviewed = publisher(&f, ReviewStatus::NotSubmitted);
        // An Admin suspends them after this request was authenticated.
        f.datastore
            .with_standing(unreviewed.account.id(), ReviewStatus::Suspended);

        assert_matches!(
            f.service.create(&unreviewed, create("One")).await,
            Err(CreateNewsletterError::Forbidden)
        );
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn staff_writes_do_not_check_a_standing() {
        let f = fixture();
        let verified = publisher(&f, ReviewStatus::Verified);
        let draft = created_as(&f, &verified, "Weekly Rust").await;
        f.datastore
            .with_standing(verified.account.id(), ReviewStatus::Suspended);

        let published = f.service.publish(&f.admin, draft.id()).await.unwrap();

        assert_eq!(published.status(), NewsletterStatus::Published);
    }
}
