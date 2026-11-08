use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::clients::http::request::RequestOptions;
use crate::outbound::email::confirmation_link;
use anyhow::Context;
use serde::Serialize;
use uuid::Uuid;

/// An [`EmailSenderPort`] that delivers email through the [Resend](https://resend.com) HTTP API.
///
/// The `HttpClient` knows the Resend base URL and API key, and owns the timeout, retries and
/// circuit breaker.
#[derive(Debug, Clone)]
pub struct ResendEmailSender {
    http_client: HttpClient,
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
    pub fn new(http_client: HttpClient, sender: String, app_base_url: String) -> Self {
        Self {
            http_client,
            sender,
            app_base_url,
        }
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

        // One fresh key per send, shared by this call's retries so Resend deduplicates them. It is
        // not derived from the subscriber or token: Resend remembers keys for 24 hours, and a
        // derived key would turn a legitimate re-send into a silent no-op.
        let options = RequestOptions::new().with_idempotency_key(Uuid::new_v4().to_string());
        self.http_client
            .post("/emails", &body, options)
            .await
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
    use crate::infra::clients::http::auth::Auth;
    use crate::infra::clients::http::http_client::HttpClient;
    use claims::{assert_err, assert_ok};
    use std::time::Duration;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sender(server: &MockServer, timeout: Duration) -> ResendEmailSender {
        let http_client = HttpClient::builder(server.uri())
            .auth(Auth::Bearer("re_test_key".to_string().into()))
            .timeout(timeout)
            .build()
            .unwrap();
        ResendEmailSender::new(
            http_client,
            "Jarida <newsletter@example.com>".to_string(),
            "http://127.0.0.1:8900".to_string(),
        )
    }

    fn idempotency_keys(requests: &[wiremock::Request]) -> Vec<String> {
        requests
            .iter()
            .map(|request| {
                request
                    .headers
                    .get("Idempotency-Key")
                    .expect("every send carries an Idempotency-Key")
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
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

    #[tokio::test]
    async fn sends_a_fresh_idempotency_key_on_each_send() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .mount(&server)
            .await;
        let sender = sender(&server, Duration::from_secs(5));
        // The same subscriber and token twice, so a key derived from either would repeat.
        let subscriber = ursula();
        let token = ConfirmationToken::generate();

        for _ in 0..2 {
            assert_ok!(sender.send_confirmation_request(&subscriber, &token).await);
        }

        let keys = idempotency_keys(&server.received_requests().await.unwrap());
        assert_eq!(keys.len(), 2);
        assert!(keys.iter().all(|key| !key.is_empty()), "{keys:?}");
        assert_ne!(keys[0], keys[1]);
    }

    #[tokio::test]
    async fn retries_a_timed_out_send_with_the_same_idempotency_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .mount(&server)
            .await;

        assert_ok!(
            sender(&server, Duration::from_millis(100))
                .send_confirmation_request(&ursula(), &ConfirmationToken::generate())
                .await
        );

        let keys = idempotency_keys(&server.received_requests().await.unwrap());
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(!keys[0].is_empty());
        assert_eq!(keys[0], keys[1]);
    }
}
