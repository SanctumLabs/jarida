use crate::domain::access::ports::dto::publisher::{
    ResendVerificationError, SignUp, SignUpError, VerifyEmailError,
};
use crate::domain::access::values::VerificationToken;
use crate::domain::shared::values::email::EmailAddress;

/// How people become Publishers, as consumed by inbound adapters (the HTTP API).
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait PublisherServicePort: Send + Sync + Clone + 'static {
    /// Sign someone up as a Publisher. For an Email Address with no Account this creates an
    /// Unverified Publisher Account with its Password and Publisher Profile and emails a
    /// verification link. For an Unverified Publisher it sends a fresh link instead; for any
    /// other Account it creates nothing and warns that address. An address over its verification
    /// request limit gets no email, and the result is the same `Ok`.
    ///
    /// # Errors
    ///
    /// - [SignUpError::Unknown] for a failure to read or store. A failure to send is logged, not
    ///   returned, so it cannot tell the caller whether the address has an Account.
    fn sign_up(&self, req: &SignUp) -> impl Future<Output = Result<(), SignUpError>> + Send;

    /// Make an Unverified Publisher's Account Active by the Verification Token from their email.
    ///
    /// # Errors
    ///
    /// - [VerifyEmailError::UnknownToken] if no token matches or it was used or replaced.
    /// - [VerifyEmailError::Expired] if it has expired.
    fn verify_email(
        &self,
        token: &VerificationToken,
    ) -> impl Future<Output = Result<(), VerifyEmailError>> + Send;

    /// Send an Unverified Publisher a fresh verification link, the old one stopping working. Does
    /// nothing, and says nothing, for any other address.
    fn resend_verification(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), ResendVerificationError>> + Send;
}
