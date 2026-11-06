use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::outbound::email::confirmation_link;
use anyhow::Context;
use reqwest::Client;
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use std::time::Duration;

/// An [`EmailSenderPort`] that delivers email through the [Resend](https://resend.com) HTTP API.
#[derive(Debug, Clone)]
pub struct ResendEmailSender {
    http_client: Client,
    /// The Resend API, `https://api.resend.com` outside tests.
    api_base_url: String,
    api_key: SecretString,
    /// The `From` of every message.
    sender: String,
    /// Where the application is reachable, used to build the confirmation link.
    app_base_url: String,
}

/// The body of `POST /emails`.
#[derive(Serialize)]
struct SendEmailRequest<'a> {
    from: &'a str,
    to: [&'a str; 1],
    subject: &'a str,
    html: &'a str,
    text: &'a str,
}

impl ResendEmailSender {
    /// # Errors
    /// Returns an error if the HTTP client cannot be built.
    pub fn new(
        api_base_url: String,
        api_key: SecretString,
        sender: String,
        app_base_url: String,
        timeout: Duration,
    ) -> Result<Self, anyhow::Error> {
        let http_client = Client::builder()
            .timeout(timeout)
            .build()
            .context("failed to build the Resend HTTP client")?;

        Ok(Self {
            http_client,
            api_base_url,
            api_key,
            sender,
            app_base_url,
        })
    }
}

impl EmailSenderPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending the confirmation request through Resend", skip_all)]
    async fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::debug!(
            subscriber_id = %subscriber.id().as_uuid(),
            "sending the confirmation request through Resend"
        );
        let link = confirmation_link(&self.app_base_url, token);
        let html = format!(
            "<p>Hello {name},</p>\
             <p>Please confirm your subscription to the newsletter by opening \
             <a href=\"{link}\">this link</a>.</p>",
            name = subscriber.name(),
        );
        let text = format!(
            "Hello {name},\n\nPlease confirm your subscription to the newsletter by opening {link}",
            name = subscriber.name(),
        );
        let body = SendEmailRequest {
            from: &self.sender,
            to: [subscriber.email().as_ref()],
            subject: "Confirm your subscription",
            html: &html,
            text: &text,
        };

        self.http_client
            .post(format!(
                "{}/emails",
                self.api_base_url.trim_end_matches('/')
            ))
            .bearer_auth(self.api_key.expose_secret())
            .json(&body)
            .send()
            .await
            .context("failed to reach Resend")?
            .error_for_status()
            .context("Resend refused the confirmation request")?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ResendEmailSender;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use claims::{assert_err, assert_ok};
    use std::time::Duration;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sender(server: &MockServer, timeout: Duration) -> ResendEmailSender {
        ResendEmailSender::new(
            server.uri(),
            "re_test_key".to_string().into(),
            "Jarida <newsletter@example.com>".to_string(),
            "http://127.0.0.1:8900".to_string(),
            timeout,
        )
        .unwrap()
    }

    fn ursula() -> Subscriber {
        Subscriber::new(
            SubscriberName::new("le guin").unwrap(),
            EmailAddress::new("ursula@example.com").unwrap(),
        )
    }

    #[tokio::test]
    async fn sends_the_confirmation_link_to_the_subscriber() {
        let server = MockServer::start().await;
        let token = ConfirmationToken::generate();
        let link = format!("http://127.0.0.1:8900/api/v1/subscriptions/confirm?token={token}");
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(header("Authorization", "Bearer re_test_key"))
            .and(body_partial_json(serde_json::json!({
                "from": "Jarida <newsletter@example.com>",
                "to": ["ursula@example.com"],
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .expect(1)
            .mount(&server)
            .await;

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_confirmation_request(&ursula(), &token)
                .await
        );

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests[0].body_json().unwrap();
        for part in ["html", "text"] {
            assert!(body[part].as_str().unwrap().contains(&link), "{body}");
        }
    }

    #[tokio::test]
    async fn fails_when_resend_refuses_the_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(422))
            .mount(&server)
            .await;

        assert_err!(
            sender(&server, Duration::from_secs(5))
                .send_confirmation_request(&ursula(), &ConfirmationToken::generate())
                .await
        );
    }

    #[tokio::test]
    async fn fails_when_resend_takes_longer_than_the_timeout() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
            .mount(&server)
            .await;

        assert_err!(
            sender(&server, Duration::from_millis(100))
                .send_confirmation_request(&ursula(), &ConfirmationToken::generate())
                .await
        );
    }
}
