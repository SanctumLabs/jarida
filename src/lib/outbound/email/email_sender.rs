use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::ports::issue_mailer::{IssueEmail, IssueMailerPort};
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::enums::SendError;
use crate::domain::outbox::values::ids::OutboxMessageId;
use crate::domain::shared::values::email::EmailAddress;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;

/// The email adapter chosen by `email.provider`, so the composition root can pick a
/// provider at startup while the service keeps one concrete type.
#[derive(Debug, Clone)]
pub enum EmailSender {
    Log(LogEmailSender),
    Resend(Box<ResendEmailSender>),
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
                ConfirmationMailerPort::send_confirmation_request(
                    sender, key, subscriber, newsletter, token,
                )
                .await
            }
        }
    }
}

impl IssueMailerPort for EmailSender {
    async fn send_issue(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        email: IssueEmail<'_>,
    ) -> Result<(), SendError> {
        match self {
            EmailSender::Log(sender) => sender.send_issue(key, subscriber, email).await,
            EmailSender::Resend(sender) => sender.send_issue(key, subscriber, email).await,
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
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
            EmailSender::Resend(boxed) => {
                let sender: &ResendEmailSender = boxed;
                AccessMailerPort::send_reinstated(sender, key, email).await
            }
        }
    }
}
