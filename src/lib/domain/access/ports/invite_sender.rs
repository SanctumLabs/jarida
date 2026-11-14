use crate::domain::access::values::InviteToken;
use crate::domain::shared::values::email::EmailAddress;

/// `InviteSenderPort` delivers an Invite to the Email Address of the Account it is for.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait InviteSenderPort: Send + Sync + Clone + 'static {
    /// Asynchronously send `email` the message that lets them accept their Invite by presenting
    /// `token`.
    ///
    /// # Errors
    ///
    /// - Any failure to hand the message over for delivery.
    fn send_invite(
        &self,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;
}
