use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::{OutboxMessageId, SendError};
use crate::domain::shared::values::email::EmailAddress;
use crate::outbound::email::{confirmation_link, confirmation_subject};

/// An email adapter that logs each message instead of delivering it.
///
/// Selected with `email.provider: log`, for local development and tests. The logged
/// confirmation link can be opened by hand to Confirm a Subscription.
///
/// An Invite is different: its token sets the invited person's password, so it is a credential and
/// is never logged, at any level, nor is the link that carries it. The log records only that an
/// invite would have been sent, and to which domain. To accept an Invite locally, use the `resend`
/// provider pointed at a mock, or the CLI. The same goes for a Verification Token: the log records
/// only that a verification email would have been sent.
#[derive(Debug, Clone)]
pub struct LogEmailSender {
    /// Where the application is reachable, used to build the confirmation link.
    base_url: String,
}

impl LogEmailSender {
    /// Takes the same settings as the Resend sender. The invite and verification URLs go unused:
    /// the links they would build carry tokens, which are never logged.
    pub fn new(base_url: String, _invite_url: String, _verification_url: String) -> Self {
        Self { base_url }
    }
}

impl ConfirmationMailerPort for LogEmailSender {
    async fn send_confirmation_request(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), SendError> {
        tracing::info!(
            message_id = %key.as_uuid(),
            subscriber_id = %subscriber.id().as_uuid(),
            subject = %confirmation_subject(newsletter),
            link = %confirmation_link(&self.base_url, token),
            "email.provider is log, so the confirmation request was logged instead of sent"
        );
        Ok(())
    }
}

impl AccessMailerPort for LogEmailSender {
    async fn send_invite(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        _token: &InviteToken,
    ) -> Result<(), SendError> {
        tracing::info!(
            message_id = %key.as_uuid(),
            recipient_domain = %domain_of(email),
            "email.provider is log, so the invite was not sent; the invite link is withheld \
             because it carries a credential"
        );
        Ok(())
    }

    async fn send_verification(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        _token: &VerificationToken,
    ) -> Result<(), SendError> {
        tracing::info!(
            message_id = %key.as_uuid(),
            recipient_domain = %domain_of(email),
            "email.provider is log, so the verification email was not sent; the link is \
             withheld because it carries a credential"
        );
        Ok(())
    }

    async fn send_already_registered(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        self.log_publisher_email_for(key, "already-registered", email);
        Ok(())
    }

    async fn send_verified(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        self.log_publisher_email_for(key, "verified", email);
        Ok(())
    }

    async fn send_rejected(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        _reason: &Reason,
    ) -> Result<(), SendError> {
        self.log_publisher_email_for(key, "rejection", email);
        Ok(())
    }

    async fn send_suspended(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        _reason: &Reason,
    ) -> Result<(), SendError> {
        self.log_publisher_email_for(key, "suspension", email);
        Ok(())
    }

    async fn send_reinstated(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        self.log_publisher_email_for(key, "reinstatement", email);
        Ok(())
    }
}

/// The domain of `email`, the only part of an address the log records.
fn domain_of(email: &EmailAddress) -> &str {
    email.as_ref().rsplit('@').next().unwrap_or_default()
}

impl LogEmailSender {
    /// Logs a Publisher email sent through the outbox: the message id and the recipient's domain,
    /// never the address or the Admin's reason.
    fn log_publisher_email_for(&self, key: &OutboxMessageId, what: &str, email: &EmailAddress) {
        tracing::info!(
            message_id = %key.as_uuid(),
            recipient_domain = %domain_of(email),
            "email.provider is log, so the {what} email was not sent"
        );
    }

    fn log_publisher_email(&self, what: &str, email: &EmailAddress) {
        tracing::info!(
            recipient_domain = %domain_of(email),
            "email.provider is log, so the {what} email was not sent"
        );
    }
}

impl PublisherNotifierPort for LogEmailSender {
    async fn send_verification(
        &self,
        email: &EmailAddress,
        _token: &VerificationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::info!(
            recipient_domain = %domain_of(email),
            "email.provider is log, so the verification email was not sent; the link is \
             withheld because it carries a credential"
        );
        Ok(())
    }

    async fn send_already_registered(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        self.log_publisher_email("already-registered", email);
        Ok(())
    }

    async fn send_verified(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        self.log_publisher_email("verified", email);
        Ok(())
    }

    async fn send_rejected(
        &self,
        email: &EmailAddress,
        _reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        self.log_publisher_email("rejection", email);
        Ok(())
    }

    async fn send_suspended(
        &self,
        email: &EmailAddress,
        _reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        self.log_publisher_email("suspension", email);
        Ok(())
    }

    async fn send_reinstated(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        self.log_publisher_email("reinstatement", email);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::LogEmailSender;
    use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
    use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
    use crate::domain::shared::values::email::EmailAddress;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Captured {
        type Writer = Captured;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn sender() -> LogEmailSender {
        LogEmailSender::new(
            "http://127.0.0.1:8900".to_string(),
            "https://admin.example.com/invite".to_string(),
            "https://publish.example.com/verify".to_string(),
        )
    }

    #[tokio::test]
    async fn the_access_mailer_logs_the_message_and_domain_but_not_the_token() {
        use crate::domain::access::ports::access_mailer::AccessMailerPort;
        use crate::domain::outbox::values::OutboxMessageId;

        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let token = InviteToken::generate();
        let key = OutboxMessageId::new();

        AccessMailerPort::send_invite(
            &sender(),
            &key,
            &EmailAddress::new("ada@example.com").unwrap(),
            &token,
        )
        .await
        .unwrap();

        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains(&key.as_uuid().to_string()), "{logged}");
        assert!(logged.contains("example.com"), "{logged}");
        assert!(!logged.contains("ada@"), "{logged}");
        assert!(!logged.contains(token.as_ref()), "{logged}");
        assert!(!logged.contains("token="), "{logged}");
    }

    #[tokio::test]
    async fn the_access_mailer_logs_each_publisher_email_without_address_token_or_reason() {
        use crate::domain::access::ports::access_mailer::AccessMailerPort;
        use crate::domain::outbox::values::OutboxMessageId;

        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let token = VerificationToken::generate();
        let sender = sender();
        let email = EmailAddress::new("ada@example.com").unwrap();
        let reason = Reason::new("a private reason").unwrap();
        let keys: Vec<OutboxMessageId> = (0..6).map(|_| OutboxMessageId::new()).collect();

        AccessMailerPort::send_verification(&sender, &keys[0], &email, &token)
            .await
            .unwrap();
        AccessMailerPort::send_already_registered(&sender, &keys[1], &email)
            .await
            .unwrap();
        AccessMailerPort::send_verified(&sender, &keys[2], &email)
            .await
            .unwrap();
        AccessMailerPort::send_rejected(&sender, &keys[3], &email, &reason)
            .await
            .unwrap();
        AccessMailerPort::send_suspended(&sender, &keys[4], &email, &reason)
            .await
            .unwrap();
        AccessMailerPort::send_reinstated(&sender, &keys[5], &email)
            .await
            .unwrap();

        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        for key in &keys {
            assert!(logged.contains(&key.as_uuid().to_string()), "{logged}");
        }
        assert!(logged.contains("example.com"), "{logged}");
        assert!(!logged.contains("ada@"), "{logged}");
        assert!(!logged.contains(token.as_ref()), "{logged}");
        assert!(!logged.contains("token="), "{logged}");
        assert!(!logged.contains("a private reason"), "{logged}");
    }

    #[tokio::test]
    async fn the_log_sender_logs_without_the_token() {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let token = VerificationToken::generate();
        let sender = sender();
        let email = EmailAddress::new("ada@example.com").unwrap();
        let reason = Reason::new("because").unwrap();

        sender.send_verification(&email, &token).await.unwrap();
        sender.send_already_registered(&email).await.unwrap();
        sender.send_verified(&email).await.unwrap();
        sender.send_rejected(&email, &reason).await.unwrap();
        sender.send_suspended(&email, &reason).await.unwrap();
        sender.send_reinstated(&email).await.unwrap();

        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("example.com"), "{logged}");
        assert!(!logged.contains("ada@"), "{logged}");
        for output in [logged, format!("{sender:?}"), format!("{token:?}")] {
            assert!(!output.contains(token.as_ref()), "{output}");
            assert!(!output.contains("token="), "{output}");
        }
    }

    #[tokio::test]
    async fn the_log_sender_accepts_a_confirmation_request_for_the_outbox() {
        use crate::domain::newsletter::entities::subscriber::Subscriber;
        use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
        use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
        use crate::domain::newsletter::values::newsletter_name::NewsletterName;
        use crate::domain::newsletter::values::subscriber_name::SubscriberName;
        use crate::domain::outbox::values::OutboxMessageId;

        let subscriber = Subscriber::new(
            SubscriberName::new("le guin").unwrap(),
            crate::domain::newsletter::values::email::EmailAddress::new("ursula@example.com")
                .unwrap(),
        );

        sender()
            .send_confirmation_request(
                &OutboxMessageId::new(),
                &subscriber,
                &NewsletterName::new("Weekly Rust").unwrap(),
                &ConfirmationToken::generate(),
            )
            .await
            .unwrap();
    }
}
