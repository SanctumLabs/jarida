use crate::domain::access::ports::invite_sender::InviteSenderPort;
use crate::domain::access::values::InviteToken;
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::shared::values::email::EmailAddress;
use crate::infra::clients::http::error::HttpError;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::clients::http::request::RequestOptions;
use crate::outbound::email::{
    INVITE_SUBJECT, confirmation_link, confirmation_subject, escape_html, invite_link,
};
use crate::outbound::tokens::token_utils::digest;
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
    /// The page that accepts an Invite, used to build the invite link.
    invite_url: String,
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
    pub fn new(
        http_client: HttpClient,
        sender: String,
        app_base_url: String,
        invite_url: String,
    ) -> Self {
        Self {
            http_client,
            sender,
            app_base_url,
            invite_url,
        }
    }

    /// Posts `body` to Resend under `options`, and says in the error what kind of failure it was.
    /// `what` names the message ("the confirmation request") in the error text.
    async fn post(
        &self,
        body: &SendEmailRequest<'_>,
        options: RequestOptions,
        what: &str,
    ) -> Result<(), anyhow::Error> {
        let result = self.http_client.post("/emails", body, options).await;
        result
            .map(|_| ())
            .or_else(|error| match error {
                // The 2xx status is the answer. The body is never read, so one over the size limit
                // tells nothing the sender needs, and failing the send would make the user
                // subscribe again and get a second email under a fresh idempotency key.
                HttpError::ResponseTooLarge => {
                    tracing::warn!(
                        "Resend answered 2xx with an oversized body; treating the send as accepted"
                    );
                    Ok(())
                }
                error => Err(error),
            })
            .map_err(|error| {
                // Say which kind of failure it was: a log reader needs to know whether the email
                // may still have gone out. The status body is never part of the message.
                let message = match &error {
                    HttpError::Timeout => {
                        "Resend did not answer in time; delivery outcome unknown".to_string()
                    }
                    // A 5xx may come after Resend accepted the request, so it proves nothing.
                    HttpError::Status { status, .. } if *status >= 500 => format!(
                        "Resend answered with an error ({status}); delivery outcome unknown"
                    ),
                    HttpError::Status { status, .. } => {
                        format!("Resend rejected {what} ({status})")
                    }
                    HttpError::InvalidRequest { .. } => {
                        format!("{what} could not be built (a local error); not sent")
                    }
                    HttpError::CircuitOpen => {
                        format!("Resend circuit breaker is open; {what} not sent")
                    }
                    _ => "failed to reach Resend".to_string(),
                };
                anyhow::Error::new(error).context(message)
            })
    }
}

impl EmailSenderPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending the confirmation request through Resend", skip_all)]
    async fn send_confirmation_request(
        &self,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), anyhow::Error> {
        tracing::debug!(
            subscriber_id = %subscriber.id().as_uuid(),
            "sending the confirmation request through Resend"
        );
        let link = confirmation_link(&self.app_base_url, token);
        let html = format!(
            "<p>Hello {name},</p>\
             <p>Please confirm your subscription to {newsletter} by opening \
             <a href=\"{link}\">this link</a>.</p>",
            name = escape_html(subscriber.name().as_ref()),
            newsletter = escape_html(newsletter.as_ref()),
        );
        let text = format!(
            "Hello {name},\n\nPlease confirm your subscription to {newsletter} by opening {link}",
            name = subscriber.name(),
        );
        let subject = confirmation_subject(newsletter);
        let body = SendEmailRequest {
            from: &self.sender,
            to: [subscriber.email().as_ref()],
            subject: &subject,
            html: &html,
            text: &text,
        };

        // One fresh key per send, shared by this call's retries so Resend deduplicates them. It is
        // not derived from the subscriber or token: Resend remembers keys for 24 hours, and a
        // derived key would turn a legitimate re-send into a silent no-op.
        let options = RequestOptions::new().with_idempotency_key(Uuid::new_v4().to_string());
        self.post(&body, options, "the confirmation request").await
    }
}

impl InviteSenderPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending the invite through Resend", skip_all)]
    async fn send_invite(
        &self,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> Result<(), anyhow::Error> {
        let link = invite_link(&self.invite_url, token);
        let html = format!(
            "<p>You have been invited to administer Jarida.</p>\
             <p>To set your password and activate your account, open \
             <a href=\"{link}\">this link</a>.</p>"
        );
        let text = format!(
            "You have been invited to administer Jarida.\n\n\
             To set your password and activate your account, open {link}"
        );
        let body = SendEmailRequest {
            from: &self.sender,
            to: [email.as_ref()],
            subject: INVITE_SUBJECT,
            html: &html,
            text: &text,
        };

        // The same invite sent twice is one email, so the key is derived from the token. It is a
        // digest: the raw token, which sets a password, never goes in a header.
        let options = RequestOptions::new()
            .with_idempotency_key(format!("invite-{}", digest(token.as_ref())));
        self.post(&body, options, "the invite").await
    }
}

#[cfg(test)]
mod tests {
    use super::ResendEmailSender;
    use crate::domain::access::ports::invite_sender::InviteSenderPort;
    use crate::domain::access::values::InviteToken;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::ports::email_sender::EmailSenderPort;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::infra::clients::http::auth::Auth;
    use crate::infra::clients::http::breaker::CircuitBreakerPolicy;
    use crate::infra::clients::http::http_client::{HttpClient, HttpClientBuilder};
    use crate::infra::clients::http::retry::RetryPolicy;
    use claims::{assert_err, assert_ok};
    use std::time::Duration;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sender(server: &MockServer, timeout: Duration) -> ResendEmailSender {
        sender_from(HttpClient::builder(server.uri()).timeout(timeout))
    }

    fn sender_from(builder: HttpClientBuilder) -> ResendEmailSender {
        let http_client = builder
            .auth(Auth::Bearer("re_test_key".to_string().into()))
            .build()
            .unwrap();
        ResendEmailSender::new(
            http_client,
            "Jarida <newsletter@example.com>".to_string(),
            "http://127.0.0.1:8900".to_string(),
            "https://admin.example.com/invite".to_string(),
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

    fn weekly_rust() -> NewsletterName {
        NewsletterName::new("Weekly Rust & Friends").unwrap()
    }

    #[tokio::test]
    async fn sends_the_confirmation_link_to_the_subscriber_naming_the_newsletter() {
        let server = MockServer::start().await;
        let token = ConfirmationToken::generate();
        let link = format!("http://127.0.0.1:8900/api/v1/subscriptions/confirm?token={token}");
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(header("Authorization", "Bearer re_test_key"))
            .and(body_partial_json(serde_json::json!({
                "from": "Jarida <newsletter@example.com>",
                "to": ["ursula@example.com"],
                "subject": "Confirm your subscription to Weekly Rust & Friends",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .expect(1)
            .mount(&server)
            .await;

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_confirmation_request(&ursula(), &weekly_rust(), &token)
                .await
        );

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests[0].body_json().unwrap();
        for part in ["html", "text"] {
            assert!(body[part].as_str().unwrap().contains(&link), "{body}");
        }
        let text = body["text"].as_str().unwrap();
        assert!(text.contains("Weekly Rust & Friends"), "{body}");
        // The HTML part escapes the name, so an `&` in it stays text.
        let html = body["html"].as_str().unwrap();
        assert!(html.contains("Weekly Rust &amp; Friends"), "{body}");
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
                .send_confirmation_request(
                    &ursula(),
                    &weekly_rust(),
                    &ConfirmationToken::generate()
                )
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
                .send_confirmation_request(
                    &ursula(),
                    &weekly_rust(),
                    &ConfirmationToken::generate()
                )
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
            assert_ok!(
                sender
                    .send_confirmation_request(&subscriber, &weekly_rust(), &token)
                    .await
            );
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
                .send_confirmation_request(
                    &ursula(),
                    &weekly_rust(),
                    &ConfirmationToken::generate()
                )
                .await
        );

        let keys = idempotency_keys(&server.received_requests().await.unwrap());
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(!keys[0].is_empty());
        assert_eq!(keys[0], keys[1]);
    }

    const SECRET_BODY: &str = "ursula@example.com is on a suppression list";

    async fn send_error(sender: &ResendEmailSender) -> anyhow::Error {
        sender
            .send_confirmation_request(&ursula(), &weekly_rust(), &ConfirmationToken::generate())
            .await
            .unwrap_err()
    }

    /// The whole chain, which is what the logs show, and never the response body.
    fn chain(error: &anyhow::Error) -> String {
        let chain = format!("{error:#}");
        assert!(!chain.contains(SECRET_BODY), "{chain}");
        assert!(!format!("{error:?}").contains(SECRET_BODY), "{error:?}");
        chain
    }

    #[tokio::test]
    async fn a_timeout_says_the_delivery_outcome_is_unknown() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(SECRET_BODY)
                    .set_delay(Duration::from_secs(2)),
            )
            .mount(&server)
            .await;

        let error = send_error(&sender(&server, Duration::from_millis(100))).await;

        let chain = chain(&error);
        assert!(error.to_string().contains("outcome unknown"), "{chain}");
    }

    #[tokio::test]
    async fn a_rejection_names_the_status_but_not_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(422).set_body_string(SECRET_BODY))
            .mount(&server)
            .await;

        let error = send_error(&sender(&server, Duration::from_secs(5))).await;

        let chain = chain(&error);
        assert!(error.to_string().contains("rejected"), "{chain}");
        assert!(error.to_string().contains("422"), "{chain}");
    }

    #[tokio::test]
    async fn a_5xx_names_the_status_and_says_the_delivery_outcome_is_unknown() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503).set_body_string(SECRET_BODY))
            .mount(&server)
            .await;
        let sender = sender_from(HttpClient::builder(server.uri()).retry(RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        }));

        let error = send_error(&sender).await;

        let chain = chain(&error);
        let message = error.to_string();
        assert!(message.contains("503"), "{chain}");
        assert!(message.contains("outcome unknown"), "{chain}");
        assert!(!message.contains("rejected"), "{chain}");
    }

    #[tokio::test]
    async fn a_request_that_cannot_be_built_says_so_and_not_that_resend_is_unreachable() {
        let server = MockServer::start().await;
        // A newline cannot appear in a header value, so the bearer header cannot be built.
        let http_client = HttpClient::builder(server.uri())
            .auth(Auth::Bearer("re_s3cret\nkey".to_string().into()))
            .build()
            .unwrap();
        let sender = ResendEmailSender::new(
            http_client,
            "Jarida <newsletter@example.com>".to_string(),
            "http://127.0.0.1:8900".to_string(),
            "https://admin.example.com/invite".to_string(),
        );

        let error = send_error(&sender).await;

        let chain = chain(&error);
        assert!(error.to_string().contains("could not be built"), "{chain}");
        assert!(!chain.contains("failed to reach"), "{chain}");
        assert!(!chain.contains("re_s3cret"), "{chain}");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_open_circuit_says_the_request_was_not_sent() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500).set_body_string(SECRET_BODY))
            .mount(&server)
            .await;
        let sender = sender_from(
            HttpClient::builder(server.uri())
                .retry(RetryPolicy {
                    max_attempts: 1,
                    ..RetryPolicy::default()
                })
                .circuit_breaker(CircuitBreakerPolicy {
                    failure_threshold: 1,
                    ..CircuitBreakerPolicy::default()
                }),
        );
        let _ = send_error(&sender).await;

        let error = send_error(&sender).await;

        let chain = chain(&error);
        assert!(error.to_string().contains("not sent"), "{chain}");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_2xx_with_an_oversized_body_is_still_a_sent_email() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(SECRET_BODY))
            .mount(&server)
            .await;
        let sender = sender_from(HttpClient::builder(server.uri()).max_response_bytes(1));

        // The sender ignores the body, and failing here would make the user subscribe again
        // and receive a second email under a fresh idempotency key.
        sender
            .send_confirmation_request(&ursula(), &weekly_rust(), &ConfirmationToken::generate())
            .await
            .unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_refused_connection_says_resend_could_not_be_reached() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let sender = sender_from(
            HttpClient::builder(format!("http://{address}")).timeout(Duration::from_secs(5)),
        );

        let error = send_error(&sender).await;

        let chain = chain(&error);
        assert!(
            error.to_string().contains("failed to reach Resend"),
            "{chain}"
        );
    }

    #[tokio::test]
    async fn sends_the_invite_link_to_the_invitee() {
        let server = MockServer::start().await;
        let token = InviteToken::generate();
        let link = format!("https://admin.example.com/invite?token={}", token.as_ref());
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(body_partial_json(serde_json::json!({
                "to": ["ada@example.com"],
                "subject": "You have been invited to administer Jarida",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .expect(2)
            .mount(&server)
            .await;
        let sender = sender(&server, Duration::from_secs(5));
        let email = EmailAddress::new("ada@example.com").unwrap();

        assert_ok!(sender.send_invite(&email, &token).await);
        assert_ok!(sender.send_invite(&email, &token).await);

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests[0].body_json().unwrap();
        for part in ["html", "text"] {
            assert!(body[part].as_str().unwrap().contains(&link), "{body}");
        }
        // Derived from a digest of the token, so a repeat deduplicates and the token is not sent
        // in a header.
        let keys = idempotency_keys(&requests);
        assert_eq!(keys[0], keys[1]);
        assert!(keys[0].starts_with("invite-"), "{keys:?}");
        assert!(!keys[0].contains(token.as_ref()), "{keys:?}");
    }
}
