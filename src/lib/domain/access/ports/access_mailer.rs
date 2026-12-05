use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::outbox::values::enums::SendError;
use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::shared::values::email::EmailAddress;

/// `AccessMailerPort` hands the access context's emails to the email service on behalf of the
/// outbox.
pub trait AccessMailerPort: Send + Sync + Clone + 'static {
    /// Send `email` the message that lets them accept their Invite by presenting `token`. Every
    /// attempt of one outbox message passes the same `key`, which the adapter sends as the
    /// idempotency key, so the service drops a repeat.
    ///
    /// # Errors
    ///
    /// - [`SendError::Retryable`] when trying again later may succeed.
    /// - [`SendError::Rejected`] when the service refused the message for good.
    ///
    /// The error text never includes a response body, an address or a token.
    fn send_invite(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Send `email` the link that verifies their Email Address by presenting `token`.
    ///
    /// Every Publisher method below follows the contract of [`Self::send_invite`]: the same `key`
    /// on every attempt, the same errors, and no response body, address or token in the error text.
    /// They send inline, so the caller (the relay) bounds concurrency.
    fn send_verification(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Tell `email` that someone tried to sign up with their address, though it already has an
    /// Account that is not waiting for verification.
    fn send_already_registered(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Tell `email` that an Admin verified their Publisher Profile.
    fn send_verified(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Tell `email` that an Admin rejected their Publisher Profile, and why.
    fn send_rejected(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Tell `email` that an Admin suspended them, and why.
    fn send_suspended(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), SendError>> + Send;

    /// Tell `email` that an Admin reinstated them. The text stands on its own: a suspension email
    /// that a later review email superseded was never sent, so it cannot refer to one.
    fn send_reinstated(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<(), SendError>> + Send;
}
