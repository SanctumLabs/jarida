use crate::domain::access::values::{Reason, VerificationToken};
use crate::domain::shared::values::email::EmailAddress;

/// `PublisherNotifierPort` delivers the messages a Publisher gets about their Account and
/// Publisher Profile.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Every method fails with any failure to hand the message over for delivery.
///
/// Implementations MUST hand the message off and return without awaiting its delivery (for
/// example by spawning the send). Sign-up and resend call these only for some addresses, so a
/// slow send would let a caller tell by the response time which addresses have an Account.
pub trait PublisherNotifierPort: Send + Sync + Clone + 'static {
    /// Send `email` the link that verifies their Email Address by presenting `token`.
    fn send_verification(
        &self,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Tell `email` that someone tried to sign up with their address, though it already has an
    /// Account that is not waiting for verification.
    fn send_already_registered(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Tell `email` that an Admin verified their Publisher Profile.
    fn send_verified(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Tell `email` that an Admin rejected their Publisher Profile, and why.
    fn send_rejected(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Tell `email` that an Admin suspended them, and why.
    fn send_suspended(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Tell `email` that an Admin reinstated them.
    fn send_reinstated(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;
}
