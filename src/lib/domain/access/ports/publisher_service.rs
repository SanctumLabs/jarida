use crate::domain::access::entities::publisher_profile::{ProfileChanges, PublisherProfile};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::publisher::{
    GetPublisherError, ProfileError, PublisherDetail, RequestReviewError, ResendVerificationError,
    ReviewError, ReviewQueueError, SignUp, SignUpError, VerifyEmailError,
};
use crate::domain::access::values::{Password, Reason, ReviewStatus, VerificationToken};
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;

/// How people become Publishers, keep their Publisher Profile, and how Admins review them, as
/// consumed by inbound adapters (the HTTP API).
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// The Profile operations are for Publishers only, and the review operations for Owners and
/// Admins only: for anyone else they fail with `Forbidden` before anything is read or written.
/// Review operations notify the Publisher after the change is stored; a failure to send is
/// logged, not returned, since the change stands.
pub trait PublisherServicePort: Send + Sync + Clone + 'static {
    /// Sign someone up as a Publisher. For an Email Address with no Account this creates an
    /// Unverified Publisher Account, with no Credential, and its Publisher Profile and emails a
    /// verification link. For an Unverified Publisher it sends a fresh link instead; for any
    /// other Account it creates nothing and warns that address. An address over its verification
    /// request limit gets no email, and the result is the same `Ok`.
    ///
    /// # Errors
    ///
    /// - [SignUpError::Unknown] for a failure to read or store. A failure to send is logged, not
    ///   returned, so it cannot tell the caller whether the address has an Account.
    fn sign_up(&self, req: &SignUp) -> impl Future<Output = Result<(), SignUpError>> + Send;

    /// Make an Unverified Publisher's Account Active by the Verification Token from their email,
    /// setting the Password they chose as its Credential. The Password is hashed only once the
    /// token is found usable and its Account still Unverified, so an unknown, used or expired
    /// token costs no hash (the token is a high-entropy secret, so the lookup's timing reveals
    /// nothing). A Password that breaks the rules never reaches here (the `Password` value
    /// object refuses it), so the token stays usable.
    ///
    /// # Errors
    ///
    /// - [VerifyEmailError::UnknownToken] if no token matches or it was used or replaced.
    /// - [VerifyEmailError::Expired] if it has expired.
    fn verify_email(
        &self,
        token: &VerificationToken,
        password: &Password,
    ) -> impl Future<Output = Result<(), VerifyEmailError>> + Send;

    /// Send an Unverified Publisher a fresh verification link, the old one stopping working. Does
    /// nothing, and says nothing, for any other address.
    fn resend_verification(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), ResendVerificationError>> + Send;

    /// The caller's own Publisher Profile.
    ///
    /// # Errors
    ///
    /// - [ProfileError::Forbidden] unless the caller is a Publisher.
    fn get_profile(
        &self,
        caller: &AuthenticatedAccount,
    ) -> impl Future<Output = Result<PublisherProfile, ProfileError>> + Send;

    /// Edit the caller's own Publisher Profile, returning it as stored. A legal name or
    /// organisation change on a Verified Profile starts re-review. Allowed while Suspended. An
    /// edit that changes nothing stores nothing. If another write stores the Profile between the
    /// read and the save, the edit is applied once more to the new Profile.
    ///
    /// # Errors
    ///
    /// - [ProfileError::Forbidden] unless the caller is a Publisher.
    /// - [ProfileError::Conflict] if another write stored the Profile both times.
    fn update_profile(
        &self,
        caller: &AuthenticatedAccount,
        changes: ProfileChanges,
    ) -> impl Future<Output = Result<PublisherProfile, ProfileError>> + Send;

    /// Send the caller's Publisher Profile for review: it becomes awaiting review.
    ///
    /// # Errors
    ///
    /// - [RequestReviewError::Forbidden] unless the caller is a Publisher.
    /// - [RequestReviewError::WrongStatus] unless the Profile is not submitted or rejected, or
    ///   if another write stored the Profile meanwhile.
    /// - [RequestReviewError::Missing] naming the fields needed for review that are empty.
    fn request_review(
        &self,
        caller: &AuthenticatedAccount,
    ) -> impl Future<Output = Result<PublisherProfile, RequestReviewError>> + Send;

    /// The Profiles waiting for an Admin: awaiting re-review first, then awaiting review, each
    /// oldest request first. With a `status`, the Profiles in that Review Status instead, oldest
    /// request first and then by Account Id. Removed Accounts, and Accounts that are no longer
    /// Publishers, are left out either way.
    ///
    /// # Errors
    ///
    /// - [ReviewQueueError::Forbidden] unless the caller is an Owner or Admin.
    fn review_queue(
        &self,
        caller: &AuthenticatedAccount,
        status: Option<ReviewStatus>,
        page: Page,
    ) -> impl Future<Output = Result<Vec<PublisherProfile>, ReviewQueueError>> + Send;

    /// One Publisher, as an Admin sees them.
    ///
    /// # Errors
    ///
    /// - [GetPublisherError::Forbidden] unless the caller is an Owner or Admin.
    /// - [GetPublisherError::NotFound] if there is no such Publisher, it was removed, or it is no
    ///   longer a Publisher.
    fn get_publisher(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> impl Future<Output = Result<PublisherDetail, GetPublisherError>> + Send;

    /// Approve a Profile awaiting review or re-review, and tell the Publisher. `viewed` is the
    /// Viewed Version: the Profile version the Admin was shown ([Self::get_publisher]). An Admin
    /// approves only what they saw, so the Profile must still be at that version.
    ///
    /// # Errors
    ///
    /// - [ReviewError::Forbidden] unless the caller is an Owner or Admin.
    /// - [ReviewError::NotFound] if there is no such Publisher, or it was removed.
    /// - [ReviewError::Changed] if the Profile is no longer at `viewed`, or another write stores
    ///   it meanwhile (it is not retried: the Admin decided on what they saw).
    /// - [ReviewError::WrongStatus] from any other Review Status.
    fn verify(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        viewed: u64,
    ) -> impl Future<Output = Result<PublisherProfile, ReviewError>> + Send;

    /// Reject a Profile awaiting review or re-review, and tell the Publisher why. A Publisher
    /// rejected out of re-review keeps their live Newsletters live. `viewed` is the Viewed
    /// Version, as for [Self::verify].
    ///
    /// # Errors
    ///
    /// As [Self::verify].
    fn reject(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        reason: &Reason,
        viewed: u64,
    ) -> impl Future<Output = Result<PublisherProfile, ReviewError>> + Send;

    /// Suspend a Verified, awaiting re-review or rejected Publisher, unpublishing every
    /// Published Newsletter they own in the same write, and tell them why. A safety action, so
    /// it takes no Viewed Version: it acts on the Profile as it is now.
    ///
    /// # Errors
    ///
    /// - [ReviewError::Forbidden] and [ReviewError::NotFound] as [Self::verify].
    /// - [ReviewError::WrongStatus] from any other Review Status, or if another write stored the
    ///   Profile while it was being suspended.
    fn suspend(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        reason: &Reason,
    ) -> impl Future<Output = Result<PublisherProfile, ReviewError>> + Send;

    /// Lift a suspension: the Profile returns to its Review Status before it, or awaits
    /// re-review if its legal name or organisation changed meanwhile. Newsletters stay
    /// Unpublished. Tells the Publisher. Like [Self::suspend], it takes no Viewed Version.
    ///
    /// # Errors
    ///
    /// As [Self::suspend], with [ReviewError::WrongStatus] unless Suspended.
    fn reinstate(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> impl Future<Output = Result<PublisherProfile, ReviewError>> + Send;
}
