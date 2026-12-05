use crate::domain::access::values::InviteToken;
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
}
