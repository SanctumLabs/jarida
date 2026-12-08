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
use crate::infra::clients::http::error::HttpError;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::clients::http::request::RequestOptions;
use crate::outbound::email::issue_email::{IssueLinks, issue_message};
use crate::outbound::email::{
    ALREADY_REGISTERED_MESSAGE, ALREADY_REGISTERED_SUBJECT, INVITE_SUBJECT, REINSTATED_MESSAGE,
    REINSTATED_SUBJECT, REJECTED_INTRO, REJECTED_SUBJECT, SUSPENDED_INTRO, SUSPENDED_SUBJECT,
    VERIFICATION_SUBJECT, VERIFIED_MESSAGE, VERIFIED_SUBJECT, confirmation_link,
    confirmation_subject, escape_html, invite_link, plain_parts, reason_parts, verification_link,
    verification_parts,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// Delivers email through the [Resend](https://resend.com) HTTP API.
///
/// The `HttpClient` knows the Resend base URL and API key, and owns the timeout, retries and
/// circuit breaker. Every send is awaited by its caller, the outbox relay, which bounds how many
/// are in flight.
#[derive(Debug, Clone)]
pub struct ResendEmailSender {
    http_client: HttpClient,
    /// The `From` of every message.
    sender: String,
    /// Where the application is reachable, used to build the confirmation link.
    app_base_url: String,
    /// The page that accepts an Invite, used to build the invite link.
    invite_url: String,
    /// The page that verifies an Email Address, used to build the verification link.
    verification_url: String,
    /// Where an Issue Email's unsubscribe links point.
    issue_links: IssueLinks,
}

/// The body of `POST /emails`.
#[derive(Serialize)]
struct SendEmailRequest<'a> {
    from: &'a str,
    to: [&'a str; 1],
    subject: &'a str,
    html: &'a str,
    text: &'a str,
    /// Extra message headers, such as the list headers of an Issue Email. Left out when empty.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<&'static str, String>,
}

impl ResendEmailSender {
    pub fn new(
        http_client: HttpClient,
        sender: String,
        app_base_url: String,
        invite_url: String,
        verification_url: String,
        issue_links: IssueLinks,
    ) -> Self {
        Self {
            http_client,
            sender,
            app_base_url,
            invite_url,
            verification_url,
            issue_links,
        }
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
    /// `Status` 429 with a `Retry-After` in seconds is throttled (the HTTP client has already
    /// waited out any wait within its own retry budget); `Status` is retryable for 408, 429, 5xx, a 409 `concurrent_idempotent_requests`, and 401
    /// and 403 (a bad API key or an unverified sending domain: our fault, which an operator can
    /// fix within the retry schedule), and rejected otherwise; `InvalidRequest` is rejected; `ResponseTooLarge` is a 2xx that the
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
            HttpError::Status {
                status: 429,
                retry_after: Some(wait),
                ..
            } => SendError::Throttled {
                retry_after: chrono::TimeDelta::from_std(wait).unwrap_or(chrono::TimeDelta::MAX),
            },
            HttpError::Status { status, body, .. } => match status {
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
                401 | 403 => {
                    // Logged on its own, since every send fails the same way until it is fixed.
                    tracing::error!(
                        status,
                        "Resend refused our credentials or sending domain; check the API key and domain"
                    );
                    SendError::Retryable(format!(
                        "Resend refused our credentials or sending domain ({status})"
                    ))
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
}

impl IssueMailerPort for ResendEmailSender {
    #[tracing::instrument(name = "Sending an issue email through Resend", skip_all)]
    async fn send_issue(
        &self,
        key: &OutboxMessageId,
        subscriber: &Subscriber,
        email: IssueEmail<'_>,
    ) -> Result<(), SendError> {
        let message = issue_message(&self.issue_links, &email);
        let body = SendEmailRequest {
            from: &self.sender,
            to: [subscriber.email().as_ref()],
            subject: &message.subject,
            html: &message.html,
            text: &message.text,
            headers: message
                .list_headers
                .map(|headers| headers.pairs().into_iter().collect())
                .unwrap_or_default(),
        };
        // The message id is the key of every attempt, so Resend drops a repeat.
        let options = RequestOptions::new().with_idempotency_key(key.as_uuid().to_string());
        self.deliver(&body, options).await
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
            headers: BTreeMap::new(),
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
            headers: BTreeMap::new(),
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
            headers: BTreeMap::new(),
        };
        let options = RequestOptions::new().with_idempotency_key(key.as_uuid().to_string());
        self.deliver(&body, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::{IssueLinks, ResendEmailSender, SendEmailRequest};
    use crate::domain::access::values::{InviteToken, Reason, VerificationToken};
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::ports::confirmation_mailer::ConfirmationMailerPort;
    use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::domain::outbox::values::enums::SendError;
    use crate::domain::outbox::values::ids::OutboxMessageId;
    use crate::infra::clients::http::auth::Auth;
    use crate::infra::clients::http::breaker::CircuitBreakerPolicy;
    use crate::infra::clients::http::http_client::{HttpClient, HttpClientBuilder};
    use crate::infra::clients::http::request::RequestOptions;
    use crate::infra::clients::http::retry::RetryPolicy;
    use claims::assert_ok;
    use std::collections::BTreeMap;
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
            "https://publish.example.com/verify".to_string(),
            IssueLinks::new(
                "https://api.example.com",
                "https://jarida.example.com/unsubscribe".to_string(),
                "Jarida <newsletter@example.com>",
            )
            .unwrap(),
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

    /// An Issue Email reaches the email service with its footer and its list headers, keyed by
    /// its message; a message without list headers sends no `headers` at all.
    #[tokio::test]
    async fn an_issue_email_carries_its_footer_and_list_headers_to_the_email_service() {
        use crate::domain::access::values::PostalAddress;
        use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
        use crate::domain::newsletter::ports::issue_mailer::{IssueEmail, IssueMailerPort};
        use crate::domain::newsletter::values::issue_subject::IssueSubject;
        use crate::domain::newsletter::values::rendition::Rendition;
        use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
        let server = MockServer::start().await;
        let newsletter_id = NewsletterId::new();
        let token = UnsubscribeToken::from_parts(SubscriptionId::new(), "mac").unwrap();
        let one_click = format!(
            "https://api.example.com/api/v1/subscriptions/unsubscribe/one-click?token={}",
            token.as_str()
        );
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(body_partial_json(serde_json::json!({
                "to": ["ursula@example.com"],
                "subject": "Issue 1",
                "headers": {
                    "List-Id": format!("<{}.example.com>", newsletter_id.as_uuid()),
                    "List-Unsubscribe": format!("<{one_click}>"),
                    "List-Unsubscribe-Post": "List-Unsubscribe=One-Click",
                },
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "1"})))
            .expect(1)
            .mount(&server)
            .await;
        // Any other email.
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "2"})))
            .mount(&server)
            .await;
        let sender = sender(&server, Duration::from_secs(5));
        let key = OutboxMessageId::new();
        let name = NewsletterName::new("Weekly Rust").unwrap();
        let subject = IssueSubject::new("Issue 1").unwrap();
        let rendition = Rendition::new("<p>Hello</p>".into(), "Hello".into()).unwrap();
        let address = PostalAddress::new("1 Main St, Nairobi").unwrap();

        assert_ok!(
            sender
                .send_issue(
                    &key,
                    &ursula(),
                    IssueEmail {
                        newsletter_id: &newsletter_id,
                        newsletter_name: &name,
                        subject: &subject,
                        rendition: &rendition,
                        postal_address: &address,
                        unsubscribe_token: &token,
                    },
                )
                .await
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(idempotency_keys(&requests), vec![key.as_uuid().to_string()]);
        let body: serde_json::Value = requests[0].body_json().unwrap();
        let html = body["html"].as_str().unwrap();
        assert!(html.starts_with("<p>Hello</p>"), "{body}");
        assert!(html.contains("1 Main St, Nairobi"), "{body}");

        // Every other email sends no headers object.
        assert_ok!(post_email(&sender).await);
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = requests[1].body_json().unwrap();
        assert!(body.get("headers").is_none(), "{body}");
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

    /// One email through `deliver`, the path every send shares, so a test sees its error mapping.
    async fn post_email(sender: &ResendEmailSender) -> Result<(), SendError> {
        let to = an_invitee();
        let body = SendEmailRequest {
            from: &sender.sender,
            to: [to.as_ref()],
            subject: "A test email",
            html: "<p>test</p>",
            text: "test",
            headers: BTreeMap::new(),
        };
        sender.deliver(&body, RequestOptions::new()).await
    }

    async fn send_error(sender: &ResendEmailSender) -> SendError {
        post_email(sender).await.unwrap_err()
    }

    /// The error as the outbox records it (its `last_error` or `outcome_reason`), which never
    /// holds the response body.
    fn chain(error: &SendError) -> String {
        let chain = error.to_string();
        assert!(!chain.contains(SECRET_BODY), "{chain}");
        assert!(!format!("{error:?}").contains(SECRET_BODY), "{error:?}");
        chain
    }

    #[tokio::test]
    async fn a_timeout_is_retryable_and_says_resend_did_not_answer() {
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

        // The email may still have gone out, so the send is tried again under the same key.
        let chain = chain(&error);
        assert!(matches!(error, SendError::Retryable(_)), "{chain}");
        assert!(chain.contains("did not answer in time"), "{chain}");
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
        assert!(matches!(error, SendError::Rejected(_)), "{chain}");
        assert!(chain.contains("rejected"), "{chain}");
        assert!(chain.contains("422"), "{chain}");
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

        // A 5xx may come after Resend accepted the request, so the send is tried again.
        let chain = chain(&error);
        assert!(matches!(error, SendError::Retryable(_)), "{chain}");
        assert!(chain.contains("503"), "{chain}");
        assert!(!chain.contains("rejected"), "{chain}");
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
            IssueLinks::new(
                "https://api.example.com",
                "https://jarida.example.com/unsubscribe".to_string(),
                "Jarida <newsletter@example.com>",
            )
            .unwrap(),
        );

        let error = send_error(&sender).await;

        let chain = chain(&error);
        assert!(matches!(error, SendError::Rejected(_)), "{chain}");
        assert!(chain.contains("could not be built"), "{chain}");
        assert!(!chain.contains("failed to reach"), "{chain}");
        assert!(!chain.contains("re_s3cret"), "{chain}");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_open_circuit_is_retryable_and_sends_nothing() {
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
        assert!(matches!(error, SendError::Retryable(_)), "{chain}");
        assert!(chain.contains("circuit breaker is open"), "{chain}");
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
        use crate::domain::outbox::values::enums::SendError;
        use crate::domain::outbox::values::ids::OutboxMessageId;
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
        async fn a_401_or_403_is_retryable_so_a_fixed_key_still_delivers() {
            for status in [401, 403] {
                let (_server, result) = answering(status, SECRET_BODY).await;
                let error = result.unwrap_err();
                assert!(
                    matches!(error, SendError::Retryable(_)),
                    "{status}: {error:?}"
                );
                assert!(error.to_string().contains(&status.to_string()), "{error}");
                assert_text_is_clean(&error);
            }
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
        assert!(matches!(error, SendError::Retryable(_)), "{chain}");
        assert!(chain.contains("failed to reach Resend"), "{chain}");
    }

    mod access_mailer {
        use super::*;
        use crate::domain::access::ports::access_mailer::AccessMailerPort;
        use crate::domain::outbox::values::enums::SendError;
        use crate::domain::outbox::values::ids::OutboxMessageId;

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
        use crate::domain::outbox::values::enums::SendError;
        use crate::domain::outbox::values::ids::OutboxMessageId;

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
    async fn a_429_asking_to_wait_past_the_clients_budget_is_throttled_for_that_long() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "120")
                    .set_body_string(SECRET_BODY),
            )
            .expect(1)
            .mount(&server)
            .await;

        let error = send_error(&sender(&server, Duration::from_secs(5))).await;

        chain(&error);
        assert_eq!(
            error,
            SendError::Throttled {
                retry_after: chrono::TimeDelta::seconds(120)
            }
        );
    }
}
