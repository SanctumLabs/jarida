use crate::domain::access::ports::invite_sender::InviteSenderPort;
use crate::domain::access::values::InviteToken;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::shared::values::email::EmailAddress;
use crate::outbound::email::{confirmation_link, confirmation_subject};

/// An [`EmailSenderPort`] that logs each message instead of delivering it.
///
/// Selected with `email.provider: log`, for local development and tests. The logged
/// confirmation link can be opened by hand to Confirm a Subscription.
///
/// An Invite is different: its token sets the invited person's password, so it is a credential and
/// is never logged, at any level, nor is the link that carries it. The log records only that an
/// invite would have been sent, and to which domain. To accept an Invite locally, use the `resend`
/// provider pointed at a mock, or the CLI.
#[derive(Debug, Clone)]
pub struct LogEmailSender {
    /// Where the application is reachable, used to build the confirmation link.
    base_url: String,
}

impl LogEmailSender {
    /// Takes the same settings as the Resend sender. The invite URL goes unused: the link it
    /// would build carries the Invite Token, which is never logged.
    pub fn new(base_url: String, _invite_url: String) -> Self {
        Self { base_url }
    }
}

impl EmailSenderPort for LogEmailSender {
    async fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::info!(
            subscriber_id = %subscriber.id().as_uuid(),
            subject = %confirmation_subject(newsletter),
            link = %confirmation_link(&self.base_url, token),
            "email.provider is log, so the confirmation request was logged instead of sent"
        );
        Ok(())
    }
}

impl InviteSenderPort for LogEmailSender {
    async fn send_invite(
        &self,
        email: &EmailAddress,
        _token: &InviteToken,
    ) -> Result<(), anyhow::Error> {
        let domain = email.as_ref().rsplit('@').next().unwrap_or_default();
        tracing::info!(
            recipient_domain = %domain,
            "email.provider is log, so the invite was not sent; the invite link is withheld \
             because it carries a credential"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::LogEmailSender;
    use crate::domain::access::ports::invite_sender::InviteSenderPort;
    use crate::domain::access::values::InviteToken;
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
        )
    }

    #[tokio::test]
    async fn the_log_sender_logs_no_token_in_debug() {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let token = InviteToken::generate();
        let sender = sender();

        sender
            .send_invite(&EmailAddress::new("ada@example.com").unwrap(), &token)
            .await
            .unwrap();

        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("example.com"), "{logged}");
        for output in [logged, format!("{sender:?}"), format!("{token:?}")] {
            assert!(!output.contains(token.as_ref()), "{output}");
            assert!(!output.contains("token="), "{output}");
        }
    }
}
