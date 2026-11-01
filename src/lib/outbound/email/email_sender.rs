use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;

/// The [`EmailSenderPort`] adapter chosen by `email.provider`, so the composition root can pick a
/// provider at startup while the service keeps one concrete type.
#[derive(Debug, Clone)]
pub enum EmailSender {
    Log(LogEmailSender),
    Resend(ResendEmailSender),
}

impl EmailSenderPort for EmailSender {
    async fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_confirmation_request(subscriber, token).await,
            EmailSender::Resend(sender) => {
                sender.send_confirmation_request(subscriber, token).await
            }
        }
    }
}
