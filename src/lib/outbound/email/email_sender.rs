use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::{OutboxMessageId, SendError};
use crate::domain::shared::values::email::EmailAddress;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;

/// The email adapter chosen by `email.provider`, so the composition root can pick a
/// provider at startup while the service keeps one concrete type.
#[derive(Debug, Clone)]
pub enum EmailSender {
    Log(LogEmailSender),
    Resend(ResendEmailSender),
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

impl AccessMailerPort for EmailSender {
    async fn send_invite(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                AccessMailerPort::send_invite(sender, key, email, token).await
            }
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_invite(sender, key, email, token).await
            }
        }
    }
    async fn send_verification(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                AccessMailerPort::send_verification(sender, key, email, token).await
            }
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_verification(sender, key, email, token).await
            }
        }
    }

    async fn send_already_registered(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                AccessMailerPort::send_already_registered(sender, key, email).await
            }
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_already_registered(sender, key, email).await
            }
        }
    }

    async fn send_verified(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => AccessMailerPort::send_verified(sender, key, email).await,
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_verified(sender, key, email).await
            }
        }
    }

    async fn send_rejected(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                AccessMailerPort::send_rejected(sender, key, email, reason).await
            }
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_rejected(sender, key, email, reason).await
            }
        }
    }

    async fn send_suspended(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => {
                AccessMailerPort::send_suspended(sender, key, email, reason).await
            }
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_suspended(sender, key, email, reason).await
            }
        }
    }

    async fn send_reinstated(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => AccessMailerPort::send_reinstated(sender, key, email).await,
            EmailSender::Resend(sender) => {
                AccessMailerPort::send_reinstated(sender, key, email).await
            }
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
            EmailSender::Log(sender) => {
                PublisherNotifierPort::send_verification(sender, email, token).await
            }
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_verification(sender, email, token).await
            }
        }
    }

    async fn send_already_registered(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => {
                PublisherNotifierPort::send_already_registered(sender, email).await
            }
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_already_registered(sender, email).await
            }
        }
    }

    async fn send_verified(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => PublisherNotifierPort::send_verified(sender, email).await,
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_verified(sender, email).await
            }
        }
    }

    async fn send_rejected(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => {
                PublisherNotifierPort::send_rejected(sender, email, reason).await
            }
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_rejected(sender, email, reason).await
            }
        }
    }

    async fn send_suspended(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => {
                PublisherNotifierPort::send_suspended(sender, email, reason).await
            }
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_suspended(sender, email, reason).await
            }
        }
    }

    async fn send_reinstated(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        match self {
            EmailSender::Log(sender) => PublisherNotifierPort::send_reinstated(sender, email).await,
            EmailSender::Resend(sender) => {
                PublisherNotifierPort::send_reinstated(sender, email).await
            }
        }
    }
}
