use crate::domain::access::values::{DisplayName, Password};
use crate::domain::shared::values::email::EmailAddress;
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
