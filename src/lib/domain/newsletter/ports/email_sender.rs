use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

/// `EmailSenderPort` delivers email to Subscribers at their Email Address.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait EmailSenderPort: Send + Sync + Clone + 'static {
    /// Asynchronously send `subscriber` the confirmation request: the message that lets them
    /// Confirm their Pending Subscription by presenting `token`.
    ///
    /// # Errors
    ///
    /// - Any failure to hand the message over for delivery.
    fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        token: &ConfirmationToken,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;
}
