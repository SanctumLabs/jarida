use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::newsletter::{
    ConfirmImageError, CreateNewsletter, CreateNewsletterError, DeleteNewsletterError,
    GetNewsletterError, ImageUploadError, ListNewslettersError, Page, PublishNewsletterError,
    RemoveImageError, RestoreNewsletterError, UnpublishError, UpdateNewsletter,
    UpdateNewsletterError,
};
use crate::domain::newsletter::ports::newsletter_images::ImageUpload;
use crate::domain::newsletter::values::image_content_type::ImageContentType;
use crate::domain::newsletter::values::image_kind::ImageKind;
use crate::domain::newsletter::values::object_key::ObjectKey;
use crate::domain::newsletter::values::restore_window::RestoreWindow;

/// The lifecycle of Newsletters, as consumed by inbound adapters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Operations that take an [AuthenticatedAccount] follow the rules in
/// [permission](crate::domain::newsletter::permission):
///
/// - A Newsletter the caller may not manage is `NotFound`, exactly as one that does not exist,
///   in every operation; listing leaves it out.
/// - A write the caller may not make to a Newsletter they may manage is `Forbidden`, before
///   anything is written. So is creating one, for a caller who may not write.
pub trait NewsletterServicePort: Send + Sync + Clone + 'static {
    /// Create a Draft Newsletter, with a Slug made from its Newsletter Name.
    ///
    /// # Errors
    ///
    /// - [CreateNewsletterError::NameTaken] if a Newsletter that is not Permanently Deleted has
    ///   the Newsletter Name, ignoring letter case. A Deleted one still within its Restore Window
    ///   does.
    fn create(
        &self,
        caller: &AuthenticatedAccount,
        req: CreateNewsletter,
    ) -> impl Future<Output = Result<Newsletter, CreateNewsletterError>> + Send;

    /// Change the Newsletter Name and Description. The Slug stays as it was.
    ///
    /// # Errors
    ///
    /// - [UpdateNewsletterError::NotFound] if there is no such Newsletter.
    /// - [UpdateNewsletterError::NameTaken] as for [Self::create].
    /// - [UpdateNewsletterError::Deleted] if the Newsletter is Deleted.
    fn update(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        req: UpdateNewsletter,
    ) -> impl Future<Output = Result<Newsletter, UpdateNewsletterError>> + Send;

    /// Make a Draft Newsletter Published, or republish an Unpublished one. Publishing a Published
    /// Newsletter changes nothing.
    ///
    /// # Errors
    ///
    /// - [PublishNewsletterError::NotFound] if there is no such Newsletter.
    /// - [PublishNewsletterError::Forbidden] if the caller may not publish, including when their
    ///   standing changed after they were authenticated.
    /// - [PublishNewsletterError::Deleted] if the Newsletter is Deleted.
    fn publish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, PublishNewsletterError>> + Send;

    /// Take a Published Newsletter down: it is hidden from the public and open to no new
    /// Subscribes, and its Subscriptions are kept. Unpublishing an Unpublished Newsletter changes
    /// nothing.
    ///
    /// # Errors
    ///
    /// - [UnpublishError::NotFound] if there is no such Newsletter.
    /// - [UnpublishError::Forbidden] if the caller may not unpublish, including when their
    ///   standing changed after they were authenticated.
    /// - [UnpublishError::NotPublished] if it is a Draft or Deleted.
    fn unpublish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, UnpublishError>> + Send;

    /// Delete a Newsletter, starting its Restore Window.
    ///
    /// # Errors
    ///
    /// - [DeleteNewsletterError::NotFound] if there is no such Newsletter.
    /// - [DeleteNewsletterError::AlreadyDeleted] if it is already Deleted.
    fn delete(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, DeleteNewsletterError>> + Send;

    /// Restore a Deleted Newsletter within its Restore Window, to the status it had when it was
    /// Deleted.
    ///
    /// # Errors
    ///
    /// - [RestoreNewsletterError::NotFound] if there is no such Newsletter.
    /// - [RestoreNewsletterError::Forbidden] if the caller may not write, or it would return to
    ///   Published and the caller may not publish.
    /// - [RestoreNewsletterError::NotDeleted] if it is not Deleted.
    /// - [RestoreNewsletterError::PermanentlyDeleted] if its Restore Window has passed.
    fn restore(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, RestoreNewsletterError>> + Send;

    /// Start uploading the Icon or Banner of a Newsletter: issue a pre-signed upload for an image
    /// of `content_type` and `size_bytes`, and record it as pending until it expires.
    ///
    /// # Errors
    ///
    /// - [ImageUploadError::NotFound] if there is no such Newsletter.
    /// - [ImageUploadError::Deleted] if the Newsletter is Deleted.
    /// - [ImageUploadError::TooLarge] if `size_bytes` is over what `kind` allows. No upload is
    ///   issued then.
    /// - [ImageUploadError::Empty] if `size_bytes` is zero.
    fn start_image_upload(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        content_type: ImageContentType,
        size_bytes: u64,
    ) -> impl Future<Output = Result<ImageUpload, ImageUploadError>> + Send;

    /// Make the uploaded object under `key` the Icon or Banner of a Newsletter, once it has been
    /// inspected. The image it replaces is deleted from storage.
    ///
    /// # Errors
    ///
    /// - [ConfirmImageError::NotFound] if there is no such Newsletter.
    /// - [ConfirmImageError::Deleted] if the Newsletter is Deleted.
    /// - [ConfirmImageError::NotPending] if `key` is not an unexpired upload started for this
    ///   image.
    /// - [ConfirmImageError::Invalid] if nothing was uploaded, or what was is too large or not a
    ///   PNG, JPEG or WebP image. The uploaded object is deleted then.
    fn confirm_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
        key: ObjectKey,
    ) -> impl Future<Output = Result<Newsletter, ConfirmImageError>> + Send;

    /// Clear the Icon or Banner of a Newsletter, and delete it from storage. Removing an image
    /// the Newsletter does not have changes nothing.
    ///
    /// # Errors
    ///
    /// - [RemoveImageError::NotFound] if there is no such Newsletter.
    /// - [RemoveImageError::Deleted] if the Newsletter is Deleted.
    fn remove_image(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        kind: ImageKind,
    ) -> impl Future<Output = Result<Newsletter, RemoveImageError>> + Send;

    /// The public URL of an image.
    fn image_url(&self, key: &ObjectKey) -> String;

    /// Every Newsletter the caller may manage that is not purged, in any status, newest first:
    /// all of them for staff, and their own for a Publisher. A Deleted Newsletter
    /// whose Restore Window has passed is Permanently Deleted but is listed until something purges
    /// it, so a caller checks [Newsletter::is_permanently_deleted].
    fn list_for_admins(
        &self,
        caller: &AuthenticatedAccount,
    ) -> impl Future<Output = Result<Vec<Newsletter>, ListNewslettersError>> + Send;

    /// A Newsletter that is not purged, in any status. As for [Self::list_for_admins], it may be
    /// a Permanently Deleted one that has not been purged yet.
    ///
    /// # Errors
    ///
    /// - [GetNewsletterError::NotFound] if there is no such Newsletter.
    fn get_for_admins(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, GetNewsletterError>> + Send;

    /// The Published Newsletters on `page`, the most recently Published first.
    fn list_published(
        &self,
        page: Page,
    ) -> impl Future<Output = Result<Vec<Newsletter>, anyhow::Error>> + Send;

    /// A Newsletter, only if it is Published.
    fn get_published(
        &self,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Option<Newsletter>, anyhow::Error>> + Send;

    /// How long a Deleted Newsletter can be restored.
    fn restore_window(&self) -> &RestoreWindow;
}
