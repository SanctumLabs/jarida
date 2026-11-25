use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::values::{DisplayName, Password};
use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A person asking to become a Publisher. Every part is parsed already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignUp {
    pub email: EmailAddress,
    pub password: Password,
    pub display_name: DisplayName,
}

/// Every outcome of a sign-up other than a failure is `Ok`, so the caller cannot tell whether the
/// address already had an Account.
#[derive(Debug, Error)]
pub enum SignUpError {
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum VerifyEmailError {
    /// No Verification Token matches, or it was used, or a newer one replaced it.
    #[error("unknown verification token")]
    UnknownToken,

    #[error("the verification token has expired")]
    Expired,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// Every outcome of a resend other than a failure is `Ok`, so the caller cannot tell whether the
/// address has an Account.
#[derive(Debug, Error)]
pub enum ResendVerificationError {
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// A Publisher reading or editing their own Publisher Profile.
#[derive(Debug, Error)]
pub enum ProfileError {
    /// The caller is not a Publisher.
    #[error("only a publisher has a publisher profile")]
    Forbidden,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RequestReviewError {
    /// The caller is not a Publisher.
    #[error("only a publisher can request review")]
    Forbidden,

    /// Review can be requested only before a first submission or after a rejection.
    #[error("review can only be requested before a first submission or after a rejection")]
    WrongStatus,

    /// The fields needed for review that the Profile lacks, by name.
    #[error("these fields are needed for review: {}", .0.join(", "))]
    Missing(Vec<&'static str>),

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// An Admin verifying, rejecting, suspending or reinstating a Publisher.
#[derive(Debug, Error)]
pub enum ReviewError {
    /// The caller is not an Owner or Admin.
    #[error("only an owner or admin can review publishers")]
    Forbidden,

    /// No such Account, or it is not a Publisher with a Profile, or it was removed.
    #[error("publisher not found")]
    NotFound,

    /// The Review Status does not allow the action, or changed while it was being taken.
    #[error("the publisher profile is not in a status that allows this")]
    WrongStatus,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ReviewQueueError {
    /// The caller is not an Owner or Admin.
    #[error("only an owner or admin can review publishers")]
    Forbidden,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum GetPublisherError {
    /// The caller is not an Owner or Admin.
    #[error("only an owner or admin can review publishers")]
    Forbidden,

    /// No such Account, or it is not a Publisher, or it was removed.
    #[error("publisher not found")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// What an Admin sees of one Publisher: their Profile, their Account's Email Address and when
/// it was created, and every Newsletter they own, whatever its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherDetail {
    pub profile: PublisherProfile,
    pub email: EmailAddress,
    pub created_at: DateTime<Utc>,
    pub newsletters: Vec<NewsletterSummary>,
}
