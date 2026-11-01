use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::outbound::email::confirmation_link;

/// An [`EmailSenderPort`] that logs each message instead of delivering it.
///
/// Selected with `email.provider: log`, for local development and tests. The logged
/// confirmation link can be opened by hand to Confirm a Subscription.
#[derive(Debug, Clone)]
pub struct LogEmailSender {
    /// Where the application is reachable, used to build the confirmation link.
    base_url: String,
}

impl LogEmailSender {
    pub fn new(base_url: String) -> Self {
        Self { base_url }
    }
}

impl EmailSenderPort for LogEmailSender {
    async fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::info!(
            subscriber_id = %subscriber.id().as_uuid(),
            link = %confirmation_link(&self.base_url, token),
            "email.provider is log, so the confirmation request was logged instead of sent"
        );
        Ok(())
    }
}
