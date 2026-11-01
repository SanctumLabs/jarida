use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

/// An [`EmailSenderPort`] that logs each message instead of delivering it.
///
/// A stand-in, selected with `email.provider: log`, until a real email provider is chosen. The
/// logged confirmation link can be opened by hand to Confirm a Subscription locally.
#[derive(Debug, Clone)]
pub struct LogEmailSender {
    /// Where the application is reachable, used to build the confirmation link.
    base_url: String,
}

impl LogEmailSender {
    pub fn new(base_url: String) -> Self {
        Self { base_url }
    }

    fn confirmation_link(&self, token: &ConfirmationToken) -> String {
        format!(
            "{}/api/v1/subscriptions/confirm?token={token}",
            self.base_url.trim_end_matches('/')
        )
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
            link = %self.confirmation_link(token),
            "no email provider is configured, so the confirmation request was logged instead of sent"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::LogEmailSender;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;

    #[test]
    fn the_confirmation_link_points_at_the_confirm_route() {
        let token = ConfirmationToken::generate();
        let sender = LogEmailSender::new("http://127.0.0.1:8900/".to_string());

        assert_eq!(
            sender.confirmation_link(&token),
            format!("http://127.0.0.1:8900/api/v1/subscriptions/confirm?token={token}")
        );
    }
}
