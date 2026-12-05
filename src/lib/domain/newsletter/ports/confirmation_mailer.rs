use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::enums::SendError;
use crate::domain::outbox::values::ids::OutboxMessageId;

/// `ConfirmationMailerPort` hands Confirmation Requests to the email service on behalf of the
/// outbox.
pub trait ConfirmationMailerPort: Send + Sync + Clone + 'static {
    /// Send `subscriber` the Confirmation Request for `newsletter`, carrying `token`. Every
    /// attempt of one outbox message passes the same `key`, which the adapter sends as the
    /// idempotency key, so the service drops a repeat.
    ///
    /// # Errors
    ///
    /// - [`SendError::Retryable`] when trying again later may succeed.
    /// - [`SendError::Rejected`] when the service refused the message for good.
    ///
    /// The error text never includes a response body, an address or a token.
    fn send_confirmation_request(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<(), SendError>> + Send;
}
