use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
use crate::domain::newsletter::entities::subscriber::Subscriber;
use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use crate::domain::outbox::values::{OutboxMessageId, SendError};
use crate::domain::shared::values::email::EmailAddress;
use crate::infra::clients::http::error::HttpError;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::clients::http::request::RequestOptions;
use crate::outbound::email::{
    ALREADY_REGISTERED_MESSAGE, ALREADY_REGISTERED_SUBJECT, INVITE_SUBJECT, REINSTATED_MESSAGE,
    REINSTATED_SUBJECT, REJECTED_INTRO, REJECTED_SUBJECT, SUSPENDED_INTRO, SUSPENDED_SUBJECT,
    VERIFICATION_SUBJECT, VERIFIED_MESSAGE, VERIFIED_SUBJECT, confirmation_link,
    confirmation_subject, escape_html, invite_link, plain_parts, reason_parts, verification_link,
    verification_parts,
};
use serde::Serialize;
use std::num::NonZeroUsize;
use std::sync::Arc;
use tokio::sync::Semaphore;
use uuid::Uuid;

/// Delivers email through the [Resend](https://resend.com) HTTP API.
///
/// The `HttpClient` knows the Resend base URL and API key, and owns the timeout, retries and
/// circuit breaker.
///
/// Clones share one cap on the Publisher emails in flight (see [`Self::dispatch`]), so build the
/// sender once and clone it.
#[derive(Debug, Clone)]
pub struct ResendEmailSender {
    http_client: HttpClient,
    /// One permit per detached Publisher email still being delivered, shared by every clone.
    pending_sends: Arc<Semaphore>,
    /// The `From` of every message.
    sender: String,
    /// Where the application is reachable, used to build the confirmation link.
    app_base_url: String,
    /// The page that accepts an Invite, used to build the invite link.
    invite_url: String,
    /// The page that verifies an Email Address, used to build the verification link.
    verification_url: String,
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
    /// A sender that delivers at most `max_pending_sends` detached Publisher emails at once.
    pub fn new(
        http_client: HttpClient,
        sender: String,
        app_base_url: String,
        invite_url: String,
        verification_url: String,
        max_pending_sends: NonZeroUsize,
    ) -> Self {
        Self {
            http_client,
            pending_sends: Arc::new(Semaphore::new(max_pending_sends.get())),
            sender,
            app_base_url,
            invite_url,
            verification_url,
        }
    }

    /// Hands a Publisher email to a detached task and returns at once, as
    /// [`PublisherNotifierPort`] requires: sign-up and resend send only for some addresses, so
    /// awaiting delivery would show by response time which addresses have an Account.
    ///
    /// A delivery failure cannot reach the caller, so it is logged here (the error chain names the
    /// kind of failure and never the response body or the message).
    ///
    /// Each detached send holds a permit from `pending_sends` until its last retry ends, so a slow
    /// provider cannot pile up sends without bound. When none is free the email is dropped and
    /// logged without the address: waiting for a permit would show in the response time.
    fn dispatch(
        &self,
        what: &'static str,
        to: &EmailAddress,
        subject: &'static str,
        html: String,
        text: String,
    ) {
        let Ok(permit) = self.pending_sends.clone().try_acquire_owned() else {
            tracing::warn!(
                monotonic_counter.publisher_emails_dropped = 1_u64,
                email = what,
                "too many publisher emails are being delivered, so this one was dropped"
            );
            return;
        };
        let sender = self.clone();
        let to = to.clone();
        tokio::spawn(async move {
            // Released when the send, retries included, has ended.
            let _permit = permit;
            let body = SendEmailRequest {
                from: &sender.sender,
                to: [to.as_ref()],
                subject,
                html: &html,
                text: &text,
            };
            // A fresh key per send, shared by its retries. Not derived from the message: a
            // legitimate re-send (a second verification link) must not become a silent no-op.
            let options = RequestOptions::new().with_idempotency_key(Uuid::new_v4().to_string());
            if let Err(error) = sender.post(&body, options, what).await {
                tracing::error!(error = ?error, email = what, "failed to deliver a publisher email");
            }
        });
    }

    /// The subject, HTML and text of a Confirmation Request.
    fn confirmation_message(
        &self,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> (String, String, String) {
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
        (confirmation_subject(newsletter), html, text)
    }

    /// Maps a failed call onto the outbox's send outcomes. The text names the status, never the
    /// body, the address or the token. The one thing read from a body is the `name` of a 409.
    ///
    /// Every `HttpError` variant: `Timeout`, `Connection`, `CircuitOpen` and `Decode` are retryable;
    /// `Status` is retryable for 408, 429, 5xx and a 409 `concurrent_idempotent_requests`, and
    /// rejected otherwise; `InvalidRequest` is rejected; `ResponseTooLarge` is a 2xx that the
    /// caller accepts before classifying (retryable here, should it ever arrive).
    fn classify(error: HttpError) -> SendError {
        match error {
            HttpError::Timeout => SendError::Retryable("Resend did not answer in time".to_string()),
            HttpError::Connection => SendError::Retryable("failed to reach Resend".to_string()),
            HttpError::CircuitOpen => {
                SendError::Retryable("Resend circuit breaker is open".to_string())
            }
            HttpError::InvalidRequest { .. } => {
                SendError::Rejected("the request could not be built (a local error)".to_string())
            }
            HttpError::Status { status, body } => match status {
                409 => match Self::conflict_name(&body).as_deref() {
                    Some("concurrent_idempotent_requests") => SendError::Retryable(
                        "Resend is still processing this idempotency key (409)".to_string(),
                    ),
                    Some("invalid_idempotent_request") => SendError::Rejected(
                        "idempotency conflict: Resend refused this key with a different body (409)"
                            .to_string(),
                    ),
                    _ => SendError::Rejected("Resend answered 409".to_string()),
                },
                408 | 429 | 500..=599 => {
                    SendError::Retryable(format!("Resend answered with status {status}"))
                }
                _ => SendError::Rejected(format!("Resend rejected the message ({status})")),
            },
            HttpError::Decode | HttpError::ResponseTooLarge => {
                SendError::Retryable("unexpected answer from Resend".to_string())
            }
        }
    }

    /// The `name` field of a Resend error body, if the body is JSON that has one.
    fn conflict_name(body: &str) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(body).ok()?;
        value.get("name")?.as_str().map(str::to_string)
    }

    /// Posts `body` and says how it went in the outbox's terms. A 2xx is accepted whatever its
    /// body, an oversized one included.
    async fn deliver(
        &self,
        body: &SendEmailRequest<'_>,
        options: RequestOptions,
    ) -> Result<(), SendError> {
        match self.http_client.post("/emails", body, options).await {
            Ok(_) => Ok(()),
            Err(HttpError::ResponseTooLarge) => {
                tracing::warn!(
                    "Resend answered 2xx with an oversized body; treating the send as accepted"
                );
                Ok(())
            }
            Err(error) => Err(Self::classify(error)),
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

impl ConfirmationMailerPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending the confirmation request through Resend", skip_all)]
    async fn send_confirmation_request(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        newsletter: &NewsletterName,
        token: &ConfirmationToken,
    ) -> Result<(), SendError> {
        let (subject, html, text) = self.confirmation_message(subscriber, newsletter, token);
        let body = SendEmailRequest {
            from: &self.sender,
            to: [subscriber.email().as_ref()],
            subject: &subject,
            html: &html,
            text: &text,
        };
        // The message id is the key of every attempt, so Resend drops a repeat.
        let options = RequestOptions::new().with_idempotency_key(key.as_uuid().to_string());
        self.deliver(&body, options).await
    }
}

impl ResendEmailSender {
    /// The HTML and text parts of an Invite email. The link carries the token, a credential, so
    /// it is built only to be placed in the message.
    fn invite_parts(&self, token: &InviteToken) -> (String, String) {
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
        (html, text)
    }
}

impl AccessMailerPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending the invite through Resend", skip_all)]
    async fn send_invite(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &InviteToken,
    ) -> Result<(), SendError> {
        let (html, text) = self.invite_parts(token);
        let body = SendEmailRequest {
            from: &self.sender,
            to: [email.as_ref()],
            subject: INVITE_SUBJECT,
            html: &html,
            text: &text,
        };
        // The message id is the key of every attempt, so Resend drops a repeat.
        let options = RequestOptions::new().with_idempotency_key(key.as_uuid().to_string());
        self.deliver(&body, options).await
    }

    #[tracing::instrument(name = "Sending the verification email through Resend", skip_all)]
    async fn send_verification(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> Result<(), SendError> {
        let (html, text) = verification_parts(&verification_link(&self.verification_url, token));
        self.deliver_publisher_email(key, email, VERIFICATION_SUBJECT, &html, &text)
            .await
    }

    #[tracing::instrument(name = "Sending the already-registered email through Resend", skip_all)]
    async fn send_already_registered(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        let (html, text) = plain_parts(ALREADY_REGISTERED_MESSAGE);
        self.deliver_publisher_email(key, email, ALREADY_REGISTERED_SUBJECT, &html, &text)
            .await
    }

    #[tracing::instrument(name = "Sending the verified email through Resend", skip_all)]
    async fn send_verified(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        let (html, text) = plain_parts(VERIFIED_MESSAGE);
        self.deliver_publisher_email(key, email, VERIFIED_SUBJECT, &html, &text)
            .await
    }

    #[tracing::instrument(name = "Sending the rejection email through Resend", skip_all)]
    async fn send_rejected(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), SendError> {
        let (html, text) = reason_parts(REJECTED_INTRO, reason);
        self.deliver_publisher_email(key, email, REJECTED_SUBJECT, &html, &text)
            .await
    }

    #[tracing::instrument(name = "Sending the suspension email through Resend", skip_all)]
    async fn send_suspended(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), SendError> {
        let (html, text) = reason_parts(SUSPENDED_INTRO, reason);
        self.deliver_publisher_email(key, email, SUSPENDED_SUBJECT, &html, &text)
            .await
    }

    #[tracing::instrument(name = "Sending the reinstatement email through Resend", skip_all)]
    async fn send_reinstated(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
    ) -> Result<(), SendError> {
        let (html, text) = plain_parts(REINSTATED_MESSAGE);
        self.deliver_publisher_email(key, email, REINSTATED_SUBJECT, &html, &text)
            .await
    }
}

impl ResendEmailSender {
    /// Sends one Publisher email inline, with the message id as the idempotency key of every
    /// attempt.
    async fn deliver_publisher_email(
        &self,
        key: &OutboxMessageId,
        email: &EmailAddress,
        subject: &str,
        html: &str,
        text: &str,
    ) -> Result<(), SendError> {
        let body = SendEmailRequest {
            from: &self.sender,
            to: [email.as_ref()],
            subject,
            html,
            text,
        };
        let options = RequestOptions::new().with_idempotency_key(key.as_uuid().to_string());
        self.deliver(&body, options).await
    }
}

impl PublisherNotifierPort for ResendEmailSender {
    async fn send_verification(
        &self,
        email: &EmailAddress,
        token: &VerificationToken,
    ) -> Result<(), anyhow::Error> {
        let (html, text) = verification_parts(&verification_link(&self.verification_url, token));
        self.dispatch(
            "the verification email",
            email,
            VERIFICATION_SUBJECT,
            html,
            text,
        );
        Ok(())
    }

    async fn send_already_registered(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        let (html, text) = plain_parts(ALREADY_REGISTERED_MESSAGE);
        self.dispatch(
            "the already-registered email",
            email,
            ALREADY_REGISTERED_SUBJECT,
            html,
            text,
        );
        Ok(())
    }

    async fn send_verified(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        let (html, text) = plain_parts(VERIFIED_MESSAGE);
        self.dispatch("the verified email", email, VERIFIED_SUBJECT, html, text);
        Ok(())
    }

    async fn send_rejected(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        let (html, text) = reason_parts(REJECTED_INTRO, reason);
        self.dispatch("the rejection email", email, REJECTED_SUBJECT, html, text);
        Ok(())
    }

    async fn send_suspended(
        &self,
        email: &EmailAddress,
        reason: &Reason,
    ) -> Result<(), anyhow::Error> {
        let (html, text) = reason_parts(SUSPENDED_INTRO, reason);
        self.dispatch("the suspension email", email, SUSPENDED_SUBJECT, html, text);
        Ok(())
    }

    async fn send_reinstated(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
        let (html, text) = plain_parts(REINSTATED_MESSAGE);
        self.dispatch(
            "the reinstatement email",
            email,
            REINSTATED_SUBJECT,
            html,
            text,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ResendEmailSender, SendEmailRequest};
    use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
    use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::outbox::values::OutboxMessageId;
    use crate::infra::clients::http::auth::Auth;
    use crate::infra::clients::http::breaker::CircuitBreakerPolicy;
    use crate::infra::clients::http::http_client::{HttpClient, HttpClientBuilder};
    use crate::infra::clients::http::request::RequestOptions;
    use crate::infra::clients::http::retry::RetryPolicy;
    use claims::assert_ok;
    use std::io::Write;
    use std::num::NonZeroUsize;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tracing_subscriber::fmt::MakeWriter;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sender(server: &MockServer, timeout: Duration) -> ResendEmailSender {
        sender_from(HttpClient::builder(server.uri()).timeout(timeout))
    }

    fn sender_from(builder: HttpClientBuilder) -> ResendEmailSender {
        sender_with_capacity(builder, 64)
    }

    fn sender_with_capacity(
        builder: HttpClientBuilder,
        max_pending_sends: usize,
    ) -> ResendEmailSender {
        let http_client = builder
            .auth(Auth::Bearer("re_test_key".to_string().into()))
            .build()
            .unwrap();
        ResendEmailSender::new(
            http_client,
            "Jarida <newsletter@example.com>".to_string(),
            "http://127.0.0.1:8900".to_string(),
            "https://admin.example.com/invite".to_string(),
            "https://publish.example.com/verify".to_string(),
            NonZeroUsize::new(max_pending_sends).unwrap(),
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

    fn an_invitee() -> EmailAddress {
        EmailAddress::new("ada@example.com").unwrap()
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
            ConfirmationMailerPort::send_confirmation_request(
                &sender(&server, Duration::from_secs(5)),
                &OutboxMessageId::new(),
                &ursula(),
                &weekly_rust(),
                &token,
            )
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

        let key = OutboxMessageId::new();

        assert_ok!(
            ConfirmationMailerPort::send_confirmation_request(
                &sender(&server, Duration::from_millis(100)),
                &key,
                &ursula(),
                &weekly_rust(),
                &ConfirmationToken::generate(),
            )
            .await
        );

        let keys = idempotency_keys(&server.received_requests().await.unwrap());
        assert_eq!(keys, vec![key.as_uuid().to_string(); 2]);
    }

    const SECRET_BODY: &str = "ursula@example.com is on a suppression list";

    /// One email through `post`, the path every send shares, so a test sees its error mapping.
    async fn post_email(sender: &ResendEmailSender) -> Result<(), anyhow::Error> {
        let to = an_invitee();
        let body = SendEmailRequest {
            from: &sender.sender,
            to: [to.as_ref()],
            subject: "A test email",
            html: "<p>test</p>",
            text: "test",
        };
        sender
            .post(&body, RequestOptions::new(), "the test email")
            .await
    }

    async fn send_error(sender: &ResendEmailSender) -> anyhow::Error {
        post_email(sender).await.unwrap_err()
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
            "https://publish.example.com/verify".to_string(),
            NonZeroUsize::new(64).unwrap(),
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
        post_email(&sender).await.unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    mod mailer {
        use super::*;
        use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
        use crate::domain::outbox::values::{OutboxMessageId, SendError};
        use crate::infra::clients::http::error::HttpError;

        fn one_attempt(server: &MockServer) -> ResendEmailSender {
            sender_from(HttpClient::builder(server.uri()).retry(RetryPolicy {
                max_attempts: 1,
                ..RetryPolicy::default()
            }))
        }

        async fn mail(sender: &ResendEmailSender, key: &OutboxMessageId) -> Result<(), SendError> {
            ConfirmationMailerPort::send_confirmation_request(
                sender,
                key,
                &ursula(),
                &weekly_rust(),
                &ConfirmationToken::generate(),
            )
            .await
        }

        async fn answering(status: u16, body: &str) -> (MockServer, Result<(), SendError>) {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            let result = mail(&one_attempt(&server), &OutboxMessageId::new()).await;
            (server, result)
        }

        fn assert_text_is_clean(error: &SendError) {
            let text = error.to_string();
            for secret in [SECRET_BODY, "ursula@example.com", "le guin"] {
                assert!(!text.contains(secret), "{text}");
            }
        }

        #[tokio::test]
        async fn the_idempotency_key_is_the_message_id() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/emails"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})),
                )
                .mount(&server)
                .await;
            let sender = sender(&server, Duration::from_secs(5));
            let key = OutboxMessageId::new();

            mail(&sender, &key).await.unwrap();
            mail(&sender, &key).await.unwrap();

            let keys = idempotency_keys(&server.received_requests().await.unwrap());
            assert_eq!(keys, vec![key.as_uuid().to_string(); 2]);
        }

        #[tokio::test]
        async fn a_503_is_retryable() {
            let (_server, result) = answering(503, SECRET_BODY).await;
            let error = result.unwrap_err();
            assert!(matches!(error, SendError::Retryable(_)), "{error:?}");
            assert!(error.to_string().contains("503"), "{error}");
            assert_text_is_clean(&error);
        }

        #[tokio::test]
        async fn a_429_is_retryable() {
            let (_server, result) = answering(429, SECRET_BODY).await;
            assert!(matches!(result, Err(SendError::Retryable(_))), "{result:?}");
        }

        #[tokio::test]
        async fn a_408_is_retryable() {
            let (_server, result) = answering(408, SECRET_BODY).await;
            assert!(matches!(result, Err(SendError::Retryable(_))), "{result:?}");
        }

        #[tokio::test]
        async fn a_422_is_rejected() {
            let (_server, result) = answering(422, SECRET_BODY).await;
            let error = result.unwrap_err();
            assert!(matches!(error, SendError::Rejected(_)), "{error:?}");
            assert!(error.to_string().contains("422"), "{error}");
            assert_text_is_clean(&error);
        }

        #[tokio::test]
        async fn a_409_concurrent_idempotent_requests_is_retryable() {
            let (_server, result) = answering(
                409,
                r#"{"name":"concurrent_idempotent_requests","message":"ursula@example.com"}"#,
            )
            .await;
            let error = result.unwrap_err();
            assert!(matches!(error, SendError::Retryable(_)), "{error:?}");
            assert_text_is_clean(&error);
        }

        #[tokio::test]
        async fn a_409_invalid_idempotent_request_is_rejected() {
            let (_server, result) = answering(
                409,
                r#"{"name":"invalid_idempotent_request","message":"ursula@example.com"}"#,
            )
            .await;
            let error = result.unwrap_err();
            assert!(matches!(error, SendError::Rejected(_)), "{error:?}");
            assert!(
                error.to_string().contains("idempotency conflict"),
                "{error}"
            );
            assert_text_is_clean(&error);
        }

        #[tokio::test]
        async fn a_409_with_an_unknown_or_unreadable_body_is_rejected_naming_the_status() {
            for body in [r#"{"name":"something_else"}"#, SECRET_BODY, ""] {
                let (_server, result) = answering(409, body).await;
                let error = result.unwrap_err();
                assert!(matches!(error, SendError::Rejected(_)), "{error:?}");
                assert!(error.to_string().contains("409"), "{error}");
                assert_text_is_clean(&error);
            }
        }

        #[tokio::test]
        async fn an_oversized_2xx_is_accepted() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_string(SECRET_BODY))
                .mount(&server)
                .await;
            let sender = sender_from(HttpClient::builder(server.uri()).max_response_bytes(1));

            mail(&sender, &OutboxMessageId::new()).await.unwrap();
        }

        #[test]
        fn transport_failures_are_retryable() {
            for error in [
                HttpError::Timeout,
                HttpError::Connection,
                HttpError::CircuitOpen,
                HttpError::Decode,
            ] {
                let shown = format!("{error:?}");
                assert!(
                    matches!(ResendEmailSender::classify(error), SendError::Retryable(_)),
                    "{shown}"
                );
            }
        }

        #[test]
        fn an_invalid_request_is_rejected() {
            let error = HttpError::InvalidRequest {
                reason: "bad".into(),
            };
            assert!(matches!(
                ResendEmailSender::classify(error),
                SendError::Rejected(_)
            ));
        }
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

    mod access_mailer {
        use super::*;
        use crate::domain::access::ports::access_mailer::AccessMailerPort;
        use crate::domain::outbox::values::{OutboxMessageId, SendError};

        async fn invite(
            sender: &ResendEmailSender,
            key: &OutboxMessageId,
            token: &InviteToken,
        ) -> Result<(), SendError> {
            AccessMailerPort::send_invite(sender, key, &an_invitee(), token).await
        }

        #[tokio::test]
        async fn the_invite_carries_the_link_and_the_message_id_is_the_idempotency_key() {
            let server = MockServer::start().await;
            let token = InviteToken::generate();
            let key = OutboxMessageId::new();
            let link = format!("https://admin.example.com/invite?token={}", token.as_ref());
            Mock::given(method("POST"))
                .and(path("/emails"))
                .and(header(
                    "Idempotency-Key",
                    key.as_uuid().to_string().as_str(),
                ))
                .and(body_partial_json(serde_json::json!({
                    "to": ["ada@example.com"],
                    "subject": "You have been invited to administer Jarida",
                })))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})),
                )
                .expect(1)
                .mount(&server)
                .await;

            assert_ok!(invite(&sender(&server, Duration::from_secs(5)), &key, &token).await);

            let requests = server.received_requests().await.unwrap();
            let body: serde_json::Value = requests[0].body_json().unwrap();
            for part in ["html", "text"] {
                assert!(body[part].as_str().unwrap().contains(&link), "{body}");
            }
        }

        #[tokio::test]
        async fn a_503_is_retryable_and_a_422_is_rejected_without_the_body_or_token() {
            for (status, retryable) in [(503, true), (422, false)] {
                let server = MockServer::start().await;
                Mock::given(method("POST"))
                    .respond_with(ResponseTemplate::new(status).set_body_string("sekrit-body"))
                    .mount(&server)
                    .await;
                let sender = sender_from(HttpClient::builder(server.uri()).retry(RetryPolicy {
                    max_attempts: 1,
                    ..RetryPolicy::default()
                }));
                let token = InviteToken::generate();

                let error = invite(&sender, &OutboxMessageId::new(), &token)
                    .await
                    .unwrap_err();

                let text = format!("{error}");
                assert_eq!(
                    matches!(error, SendError::Retryable(_)),
                    retryable,
                    "{text}"
                );
                assert!(!text.contains("sekrit-body"), "{text}");
                assert!(!text.contains(token.as_ref()), "{text}");
            }
        }
    }

    mod publisher_emails {
        use super::*;
        use crate::domain::access::ports::access_mailer::AccessMailerPort;
        use crate::domain::outbox::values::{OutboxMessageId, SendError};

        /// One Publisher email, sent through `AccessMailerPort` under `key`.
        #[derive(Clone, Copy, Debug)]
        enum Which {
            Verification,
            AlreadyRegistered,
            Verified,
            Rejected,
            Suspended,
            Reinstated,
        }

        const ALL: [(Which, &str); 6] = [
            (Which::Verification, "Verify your email address for Jarida"),
            (
                Which::AlreadyRegistered,
                "Someone tried to sign up to Jarida with your address",
            ),
            (Which::Verified, "Your Jarida publisher profile is verified"),
            (
                Which::Rejected,
                "Your Jarida publisher profile was not verified",
            ),
            (
                Which::Suspended,
                "Your Jarida publisher account is suspended",
            ),
            (
                Which::Reinstated,
                "Your Jarida publisher account is reinstated",
            ),
        ];

        async fn send(
            sender: &ResendEmailSender,
            which: Which,
            key: &OutboxMessageId,
            token: &VerificationToken,
            reason: &Reason,
        ) -> Result<(), SendError> {
            let to = ada();
            match which {
                Which::Verification => {
                    AccessMailerPort::send_verification(sender, key, &to, token).await
                }
                Which::AlreadyRegistered => {
                    AccessMailerPort::send_already_registered(sender, key, &to).await
                }
                Which::Verified => AccessMailerPort::send_verified(sender, key, &to).await,
                Which::Rejected => AccessMailerPort::send_rejected(sender, key, &to, reason).await,
                Which::Suspended => {
                    AccessMailerPort::send_suspended(sender, key, &to, reason).await
                }
                Which::Reinstated => AccessMailerPort::send_reinstated(sender, key, &to).await,
            }
        }

        async fn body_of_only_request(server: &MockServer) -> serde_json::Value {
            let requests = server.received_requests().await.unwrap();
            assert_eq!(requests.len(), 1);
            requests[0].body_json().unwrap()
        }

        #[tokio::test]
        async fn each_email_goes_to_the_address_with_its_subject_under_the_message_id() {
            for (which, subject) in ALL {
                let server = MockServer::start().await;
                let key = OutboxMessageId::new();
                Mock::given(method("POST"))
                    .and(path("/emails"))
                    .and(header(
                        "Idempotency-Key",
                        key.as_uuid().to_string().as_str(),
                    ))
                    .and(body_partial_json(serde_json::json!({
                        "from": "Jarida <newsletter@example.com>",
                        "to": ["ada@example.com"],
                        "subject": subject,
                    })))
                    .respond_with(
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})),
                    )
                    .expect(1)
                    .mount(&server)
                    .await;

                let result = send(
                    &sender(&server, Duration::from_secs(5)),
                    which,
                    &key,
                    &VerificationToken::generate(),
                    &Reason::new("because").unwrap(),
                )
                .await;

                assert_ok!(result, "{which:?}");
                // `expect(1)` is checked when the server drops.
            }
        }

        #[tokio::test]
        async fn the_verification_email_carries_the_link() {
            let server = accepting_server().await;
            let token = VerificationToken::generate();
            let link = format!(
                "https://publish.example.com/verify?token={}",
                token.as_ref()
            );

            assert_ok!(
                AccessMailerPort::send_verification(
                    &sender(&server, Duration::from_secs(5)),
                    &OutboxMessageId::new(),
                    &ada(),
                    &token
                )
                .await
            );

            let body = body_of_only_request(&server).await;
            for part in ["html", "text"] {
                let content = body[part].as_str().unwrap();
                assert!(content.contains(&link), "{body}");
                assert!(content.contains("choose a password"), "{body}");
            }
            assert!(!body["subject"].as_str().unwrap().contains(token.as_ref()));
        }

        #[tokio::test]
        async fn the_already_registered_email_has_no_link_and_promises_no_reset() {
            let server = accepting_server().await;

            assert_ok!(
                AccessMailerPort::send_already_registered(
                    &sender(&server, Duration::from_secs(5)),
                    &OutboxMessageId::new(),
                    &ada()
                )
                .await
            );

            let body = body_of_only_request(&server).await;
            for part in ["html", "text"] {
                let content = body[part].as_str().unwrap();
                assert!(!content.contains("http"), "{body}");
                assert!(content.contains("if it was you, log in"), "{body}");
                assert!(!content.to_lowercase().contains("reset"), "{body}");
            }
        }

        #[tokio::test]
        async fn rejection_and_suspension_carry_the_reason_escaped_in_the_html() {
            for which in [Which::Rejected, Which::Suspended] {
                let server = accepting_server().await;
                let reason = Reason::new("Name <b>unclear</b> & \"vague\"").unwrap();

                assert_ok!(
                    send(
                        &sender(&server, Duration::from_secs(5)),
                        which,
                        &OutboxMessageId::new(),
                        &VerificationToken::generate(),
                        &reason
                    )
                    .await
                );

                let body = body_of_only_request(&server).await;
                let html = body["html"].as_str().unwrap();
                assert!(
                    html.contains("Name &lt;b&gt;unclear&lt;/b&gt; &amp; &quot;vague&quot;"),
                    "{which:?} {body}"
                );
                assert!(!html.contains("<b>"), "{which:?} {body}");
                assert!(body["text"].as_str().unwrap().contains(reason.as_ref()));
                assert!(!body["subject"].as_str().unwrap().contains("unclear"));
            }
        }

        #[tokio::test]
        async fn the_reinstated_email_stands_alone() {
            let server = accepting_server().await;

            assert_ok!(
                AccessMailerPort::send_reinstated(
                    &sender(&server, Duration::from_secs(5)),
                    &OutboxMessageId::new(),
                    &ada()
                )
                .await
            );

            let body = body_of_only_request(&server).await;
            for part in ["html", "text"] {
                let content = body[part].as_str().unwrap().to_lowercase();
                assert!(content.contains("active again"), "{body}");
                // It must not assume the reader saw a suspension email: a quick suspend and
                // reinstate sends only this one.
                for stale in ["suspend", "earlier", "previous", "before", "email"] {
                    assert!(!content.contains(stale), "{stale}: {body}");
                }
            }
        }

        #[tokio::test]
        async fn a_503_is_retryable_and_a_422_is_rejected_without_the_body_or_token() {
            for (which, _) in ALL {
                for (status, retryable) in [(503, true), (422, false)] {
                    let server = MockServer::start().await;
                    Mock::given(method("POST"))
                        .respond_with(ResponseTemplate::new(status).set_body_string("sekrit-body"))
                        .mount(&server)
                        .await;
                    let sender =
                        sender_from(HttpClient::builder(server.uri()).retry(RetryPolicy {
                            max_attempts: 1,
                            ..RetryPolicy::default()
                        }));
                    let token = VerificationToken::generate();

                    let error = send(
                        &sender,
                        which,
                        &OutboxMessageId::new(),
                        &token,
                        &Reason::new("because").unwrap(),
                    )
                    .await
                    .unwrap_err();

                    let text = format!("{error}");
                    assert_eq!(
                        matches!(error, SendError::Retryable(_)),
                        retryable,
                        "{which:?} {text}"
                    );
                    assert!(!text.contains("sekrit-body"), "{text}");
                    assert!(!text.contains("ada@"), "{text}");
                    assert!(!text.contains(token.as_ref()), "{text}");
                }
            }
        }
    }

    /// Waits for the detached send to reach the mock, then returns the body of the first request.
    async fn delivered_body(server: &MockServer) -> serde_json::Value {
        for _ in 0..200 {
            if let Some(request) = server.received_requests().await.unwrap().first() {
                return request.body_json().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the message never reached the mock server");
    }

    async fn accepting_server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .mount(&server)
            .await;
        server
    }

    fn ada() -> EmailAddress {
        EmailAddress::new("ada@example.com").unwrap()
    }

    #[tokio::test]
    async fn the_verification_email_carries_the_link() {
        let server = accepting_server().await;
        let token = VerificationToken::generate();
        let link = format!(
            "https://publish.example.com/verify?token={}",
            token.as_ref()
        );

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_verification(&ada(), &token)
                .await
        );

        let body = delivered_body(&server).await;
        assert_eq!(body["to"], serde_json::json!(["ada@example.com"]));
        for part in ["html", "text"] {
            let content = body[part].as_str().unwrap();
            assert!(content.contains(&link), "{body}");
            assert!(content.contains("choose a password"), "{body}");
        }
        assert!(!body["subject"].as_str().unwrap().contains(token.as_ref()));
    }

    #[tokio::test]
    async fn the_already_registered_email_has_no_link() {
        let server = accepting_server().await;

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_already_registered(&ada())
                .await
        );

        let body = delivered_body(&server).await;
        for part in ["html", "text"] {
            let content = body[part].as_str().unwrap();
            assert!(!content.contains("http"), "{body}");
            assert!(!content.contains("token"), "{body}");
            assert!(
                content.contains(
                    "Someone tried to sign up with your address; if it was you, log in; if you \
                     can't, contact the service operator."
                ),
                "{body}"
            );
            // There is no self-service password reset yet, so the email must not promise one.
            assert!(!content.to_lowercase().contains("reset"), "{body}");
        }
    }

    #[tokio::test]
    async fn the_rejection_email_carries_the_escaped_reason() {
        let server = accepting_server().await;
        let reason = Reason::new("Name <b>unclear</b> & \"vague\"").unwrap();

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_rejected(&ada(), &reason)
                .await
        );

        let body = delivered_body(&server).await;
        let html = body["html"].as_str().unwrap();
        assert!(
            html.contains("Name &lt;b&gt;unclear&lt;/b&gt; &amp; &quot;vague&quot;"),
            "{body}"
        );
        assert!(!html.contains("<b>"), "{body}");
        assert!(body["text"].as_str().unwrap().contains(reason.as_ref()));
        assert!(!body["subject"].as_str().unwrap().contains("unclear"));
    }

    #[tokio::test]
    async fn the_suspension_email_carries_the_escaped_reason() {
        let server = accepting_server().await;
        let reason = Reason::new("spam <script>").unwrap();

        assert_ok!(
            sender(&server, Duration::from_secs(5))
                .send_suspended(&ada(), &reason)
                .await
        );

        let body = delivered_body(&server).await;
        assert!(
            body["html"]
                .as_str()
                .unwrap()
                .contains("spam &lt;script&gt;")
        );
        assert!(!body["html"].as_str().unwrap().contains("<script>"));
    }

    #[tokio::test]
    async fn the_verified_and_reinstated_emails_are_sent() {
        for reinstated in [false, true] {
            let server = accepting_server().await;
            let sender = sender(&server, Duration::from_secs(5));
            if reinstated {
                assert_ok!(sender.send_reinstated(&ada()).await);
            } else {
                assert_ok!(sender.send_verified(&ada()).await);
            }
            let body = delivered_body(&server).await;
            assert_eq!(body["to"], serde_json::json!(["ada@example.com"]));
        }
    }

    #[tokio::test]
    async fn the_notifier_returns_before_delivery_completes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(3)))
            .mount(&server)
            .await;
        let sender = sender(&server, Duration::from_secs(10));

        let started = std::time::Instant::now();
        assert_ok!(
            sender
                .send_verification(&ada(), &VerificationToken::generate())
                .await
        );

        // Delivery takes 3 seconds, so a call that awaited it could not return this fast.
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }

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

    /// Waits until no detached send holds a permit, so every send that was started has ended.
    async fn wait_until_idle(sender: &ResendEmailSender, capacity: u32) {
        let all = tokio::time::timeout(
            Duration::from_secs(5),
            sender.pending_sends.acquire_many(capacity),
        )
        .await
        .expect("the detached sends did not release their permits")
        .unwrap();
        drop(all);
    }

    #[tokio::test]
    async fn sends_past_the_cap_are_dropped_and_logged_until_a_permit_is_free() {
        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let server = MockServer::start().await;
        // Slow enough that the first send is still in flight when the second is made.
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "1"}))
                    .set_delay(Duration::from_millis(300)),
            )
            .mount(&server)
            .await;
        let sender = sender_with_capacity(
            HttpClient::builder(server.uri()).timeout(Duration::from_secs(5)),
            1,
        );

        assert_ok!(sender.send_verified(&ada()).await);
        assert_eq!(sender.pending_sends.available_permits(), 0);
        // The cap is reached, so this one is dropped, and returns as fast.
        assert_ok!(sender.send_reinstated(&ada()).await);
        assert_eq!(sender.pending_sends.available_permits(), 0);

        // Once the first send ends, its permit is free and sends resume.
        wait_until_idle(&sender, 1).await;
        assert_ok!(sender.send_verified(&ada()).await);
        wait_until_idle(&sender, 1).await;

        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            requests.len(),
            2,
            "the dropped send must never reach Resend"
        );
        for request in &requests {
            let body: serde_json::Value = request.body_json().unwrap();
            assert_eq!(
                body["subject"], "Your Jarida publisher profile is verified",
                "{body}"
            );
        }
        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert_eq!(
            logged.matches("so this one was dropped").count(),
            1,
            "{logged}"
        );
        assert!(logged.contains("WARN"), "{logged}");
        assert!(logged.contains("the reinstatement email"), "{logged}");
        assert!(!logged.contains("ada@"), "{logged}");
    }
}
