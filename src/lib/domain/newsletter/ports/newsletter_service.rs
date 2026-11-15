use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::Newsletter;
use crate::domain::newsletter::ports::dto::newsletter::{
    CreateNewsletter, CreateNewsletterError, DeleteNewsletterError, GetNewsletterError,
    ListNewslettersError, Page, PublishNewsletterError, RestoreNewsletterError, UpdateNewsletter,
    UpdateNewsletterError,
};
use crate::domain::newsletter::values::restore_window::RestoreWindow;

/// The lifecycle of Newsletters, as consumed by inbound adapters.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Operations that take an [AuthenticatedAccount] are for Accounts that may manage Newsletters:
/// for any other, they fail with `Forbidden` before anything is read or written.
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

    /// Make a Draft Newsletter Published. Publishing a Published Newsletter changes nothing.
    ///
    /// # Errors
    ///
    /// - [PublishNewsletterError::NotFound] if there is no such Newsletter.
    /// - [PublishNewsletterError::Deleted] if the Newsletter is Deleted.
    fn publish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, PublishNewsletterError>> + Send;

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

    /// Restore a Deleted Newsletter within its Restore Window, to Published if it had been
    /// Published and to Draft if not.
    ///
    /// # Errors
    ///
    /// - [RestoreNewsletterError::NotFound] if there is no such Newsletter.
    /// - [RestoreNewsletterError::NotDeleted] if it is not Deleted.
    /// - [RestoreNewsletterError::PermanentlyDeleted] if its Restore Window has passed.
    fn restore(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> impl Future<Output = Result<Newsletter, RestoreNewsletterError>> + Send;

    /// Every Newsletter that is not Permanently Deleted, in any status, newest first.
    fn list_for_admins(
        &self,
        caller: &AuthenticatedAccount,
    ) -> impl Future<Output = Result<Vec<Newsletter>, ListNewslettersError>> + Send;

    /// A Newsletter that is not Permanently Deleted, in any status.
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
