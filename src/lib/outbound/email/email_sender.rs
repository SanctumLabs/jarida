use crate::domain::access::ports::invite_sender::InviteSenderPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::{OutboxMessageId, SendError};
use crate::domain::shared::values::email::EmailAddress;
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
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => {
                EmailSenderPort::send_confirmation_request(sender, subscriber, newsletter, token)
                    .await
            }
            EmailSender::Resend(sender) => {
                EmailSenderPort::send_confirmation_request(sender, subscriber, newsletter, token)
                    .await
            }
        }
    }
}

impl ConfirmationMailerPort for EmailSender {
    async fn send_confirmation_request(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                ConfirmationMailerPort::send_confirmation_request(
                    sender, key, subscriber, newsletter, token,
                )
                .await
            }
            EmailSender::Resend(sender) => {
                ConfirmationMailerPort::send_confirmation_request(
                    sender, key, subscriber, newsletter, token,
                )
                .await
            }
        }
    }
}

impl InviteSenderPort for EmailSender {
    async fn send_invite(
        &self,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_invite(email, token).await,
            EmailSender::Resend(sender) => sender.send_invite(email, token).await,
        }
    }
}

impl PublisherNotifierPort for EmailSender {
    async fn send_verification(
        &self,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_verification(email, token).await,
            EmailSender::Resend(sender) => sender.send_verification(email, token).await,
        }
    }

    async fn send_already_registered(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_already_registered(email).await,
            EmailSender::Resend(sender) => sender.send_already_registered(email).await,
        }
    }

    async fn send_verified(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_verified(email).await,
            EmailSender::Resend(sender) => sender.send_verified(email).await,
        }
    }

    async fn send_rejected(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_rejected(email, reason).await,
            EmailSender::Resend(sender) => sender.send_rejected(email, reason).await,
        }
    }

    async fn send_suspended(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_suspended(email, reason).await,
            EmailSender::Resend(sender) => sender.send_suspended(email, reason).await,
        }
    }

    async fn send_reinstated(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => sender.send_reinstated(email).await,
            EmailSender::Resend(sender) => sender.send_reinstated(email).await,
        }
    }
}
