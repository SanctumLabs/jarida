use crate::conf::test_db::{TestDb, spawn_db};
use crate::conf::test_storage::{BUCKET, TestStorage, spawn_storage};
use jarida_lib::app::application::Application;
use jarida_lib::app::config::email_settings::{EmailProvider, ResendSettings};
use jarida_lib::app::config::settings::{Settings, get_configuration};
use jarida_lib::domain::newsletter::entities::id::SubscriptionId;
use jarida_lib::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
use jarida_lib::infra::telemetry::logging::{get_logger_subscriber, init_logger_subscriber};
use jarida_lib::outbound::tokens::hmac_unsubscribe_tokens::HmacUnsubscribeTokens;
use once_cell::sync::Lazy;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The subject of every Invite email the application sends.
const INVITE_SUBJECT: &str = "You have been invited to administer Jarida";
/// The subject of every verification email the application sends a Publisher.
const VERIFICATION_SUBJECT: &str = "Verify your email address for Jarida";
/// Invite and Verification Tokens are 64 lowercase hex characters.
const TOKEN_LEN: usize = 64;
/// How long a test waits for an email the outbox relay sends after the response.
const EMAIL_WAIT: Duration = Duration::from_secs(10);
/// How long `settle_outbox` waits for the relay to deliver what is due.
const OUTBOX_SETTLE_WAIT: Duration = Duration::from_secs(5);

/// Initialises the `tracing` stack once for the whole test binary. Logs go to stdout when
/// `TEST_LOG` is set to anything but `false` or `0` (`make test.integration` sets it to `true`),
/// and are discarded otherwise. `RUST_LOG` overrides the `debug` default.
static TRACING: Lazy<()> = Lazy::new(|| {
    let name = "jarida-test".to_string();
    let level = "debug".to_string();
    let show_logs = std::env::var("TEST_LOG").is_ok_and(|v| v != "false" && v != "0");
    if show_logs {
        init_logger_subscriber(get_logger_subscriber(name, level, std::io::stdout));
    } else {
        init_logger_subscriber(get_logger_subscriber(name, level, std::io::sink));
    }
});

#[derive(Debug)]
pub struct TestApp {
    address: String,
    test_db: TestDb,
    configuration: Settings,
    /// Stands in for Resend: accepts every `POST /emails` and keeps the requests.
    email_server: MockServer,
    /// Present for apps made with `spawn_app_with_storage`.
    storage: Option<TestStorage>,
}

impl TestApp {
    pub fn get_address(&self) -> String {
        self.address.clone()
    }

    /// Retrieves a clone of the `TestDb` instance associated with the current object.
    ///
    /// # Returns
    ///
    /// * `TestDb` - A cloned instance of the `TestDb`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// let db_instance = object.test_db();
    /// // Use `db_instance` as needed
    /// ```
    pub fn get_test_db(&self) -> TestDb {
        self.test_db.clone()
    }

    /// The settings the application under test runs with, for calling the command line
    /// functions (`app::cli`) against the same database.
    pub fn configuration(&self) -> Settings {
        self.configuration.clone()
    }

    /// The Ministack the application stores images in.
    ///
    /// # Panics
    ///
    /// When the app was made with `spawn_app`, which starts no Ministack.
    pub fn storage(&self) -> TestStorage {
        self.storage
            .clone()
            .expect("This app has no storage: use spawn_app_with_storage.")
    }

    /// The stand-in for Resend, for a test that changes how it answers or inspects what it got.
    pub fn email_server(&self) -> &MockServer {
        &self.email_server
    }

    /// The Confirmation Tokens in the confirmation emails sent to `email` so far, oldest first.
    /// Confirmation Requests are sent by the outbox relay after the response, so it first waits
    /// for every message that is due to settle.
    pub async fn confirmation_tokens(&self, email: &str) -> Vec<String> {
        self.settle_outbox().await;
        let requests = self
            .email_server
            .received_requests()
            .await
            .expect("Request recording is disabled on the email server.");
        requests
            .iter()
            .filter(|request| request.url.path() == "/emails")
            .filter_map(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(&request.body).expect("The email body is not JSON.");
                if !body["subject"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Confirm your subscription"))
                    || !body["to"].to_string().contains(email)
                {
                    return None;
                }
                let text = body["text"].as_str().expect("The email has no text body.");
                let (_, after) = text
                    .split_once("token=")
                    .expect("The confirmation email has no token.");
                Some(
                    after
                        .chars()
                        .take_while(|c| c.is_ascii_hexdigit())
                        .collect(),
                )
            })
            .collect()
    }

    /// The Unsubscribe Token for `subscription_id`, signed with the key the application under
    /// test runs with: the token the application's own unsubscribe link carries. Unsubscribe
    /// Tokens are never stored, so a test builds one.
    pub fn unsubscribe_token(&self, subscription_id: Uuid) -> String {
        let secret = self
            .configuration
            .subscriptions
            .validated_unsubscribe_secret()
            .expect("The test configuration has no valid unsubscribe secret.");
        HmacUnsubscribeTokens::new(secret)
            .issue(&SubscriptionId::from(subscription_id))
            .as_str()
            .to_string()
    }

    /// The text bodies of the emails with subject `subject` sent to `email` so far, oldest first.
    pub async fn emails(&self, email: &str, subject: &str) -> Vec<String> {
        let requests = self
            .email_server
            .received_requests()
            .await
            .expect("Request recording is disabled on the email server.");
        requests
            .iter()
            .filter(|request| request.url.path() == "/emails")
            .filter_map(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(&request.body).expect("The email body is not JSON.");
                if body["subject"] != subject || !body["to"].to_string().contains(email) {
                    return None;
                }
                Some(
                    body["text"]
                        .as_str()
                        .expect("The email has no text body.")
                        .to_string(),
                )
            })
            .collect()
    }

    /// Waits until at least `count` emails with subject `subject` have been sent to `email`, and
    /// returns their text bodies, oldest first. Emails are recorded in the outbox and sent by its
    /// relay after the response, so a test polls for them. Fails after [EMAIL_WAIT].
    pub async fn wait_for_emails(&self, email: &str, subject: &str, count: usize) -> Vec<String> {
        let deadline = Instant::now() + EMAIL_WAIT;
        loop {
            let emails = self.emails(email, subject).await;
            if emails.len() >= count {
                return emails;
            }
            assert!(
                Instant::now() < deadline,
                "only {} of {count} emails \"{subject}\" reached {email} within {EMAIL_WAIT:?}",
                emails.len()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Waits until no `pending` outbox message is due, so every email the relay can send has
    /// been settled one way or another. It waits on due rows of every kind, so a row of a kind
    /// no handler claims never settles, and the call panics at the deadline.
    /// Messages waiting for a retry are not due, and are not waited for.
    ///
    /// # Panics
    ///
    /// When a message is still due after [OUTBOX_SETTLE_WAIT].
    pub async fn settle_outbox(&self) {
        let pool = self.test_db.pool();
        let deadline = Instant::now() + OUTBOX_SETTLE_WAIT;
        loop {
            let due: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM outbox_messages WHERE status = 'pending' AND available_at <= now()",
            )
            .fetch_one(&pool)
            .await
            .expect("Failed to count the due outbox messages.");
            if due == 0 {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{due} outbox messages were still due after {OUTBOX_SETTLE_WAIT:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// The Verification Token in the `count`th verification email sent to `email`, waiting for it
    /// to arrive. Verification Tokens are stored only as digests, so the emails are the one place
    /// a test can read them.
    pub async fn verification_token(&self, email: &str, count: usize) -> String {
        let emails = self
            .wait_for_emails(email, VERIFICATION_SUBJECT, count)
            .await;
        token_in(&emails[count - 1])
    }

    /// The Invite Tokens in the Invite emails sent so far, oldest first. Invite Tokens are stored
    /// only as digests, so the emails are the one place a test can read them. Invites are sent by
    /// the outbox relay after the response, so it first waits for every message that is due to
    /// settle.
    pub async fn invite_tokens(&self) -> Vec<String> {
        self.settle_outbox().await;
        let requests = self
            .email_server
            .received_requests()
            .await
            .expect("Request recording is disabled on the email server.");
        requests
            .iter()
            .filter(|request| request.url.path() == "/emails")
            .filter_map(|request| {
                let body: serde_json::Value =
                    serde_json::from_slice(&request.body).expect("The email body is not JSON.");
                if body["subject"] != INVITE_SUBJECT {
                    return None;
                }
                let text = body["text"].as_str().expect("The email has no text body.");
                Some(token_in(text))
            })
            .collect()
    }
}

/// The token in the `token=<64 hex>` query parameter of the invite or verification link in
/// `text`.
fn token_in(text: &str) -> String {
    let (_, after) = text.split_once("token=").expect("The email has no token.");
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    assert_eq!(token.len(), TOKEN_LEN, "unexpected token: {token}");
    token
}

/// An application with its own Postgres, and no Ministack: image storage is configured but never
/// reached. Starting Ministack costs seconds, so only tests that upload images use
/// `spawn_app_with_storage`.
pub async fn spawn_app() -> TestApp {
    spawn(false, |_| {}).await
}

/// `spawn_app`, with `change` applied to the configuration last.
pub async fn spawn_app_with(change: impl FnOnce(&mut Settings)) -> TestApp {
    spawn(false, change).await
}

/// `spawn_app`, plus a Ministack the application's `storage` settings point at. Its bucket is
/// publicly readable, and `cdn_base_url` is the bucket's URL, so a public image URL can be
/// fetched.
pub async fn spawn_app_with_storage() -> TestApp {
    spawn(true, |_| {}).await
}

async fn spawn(with_storage: bool, change: impl FnOnce(&mut Settings)) -> TestApp {
    let database = spawn_db().await;
    let storage = if with_storage {
        Some(spawn_public_storage().await)
    } else {
        None
    };

    // Every email goes to a stand-in for Resend, which accepts it.
    let email_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "test"})))
        .mount(&email_server)
        .await;

    let configuration = {
        let mut c = get_configuration().expect("Failed to read configuration.");
        c.application.port = 0;
        c.database = database.db_settings();
        // The cheapest argon2 cost, so the suite spends its time on behaviour rather than on
        // hashing. The adapter's own tests cover the production cost.
        c.password_hashing.memory_cost = 8;
        c.password_hashing.time_cost = 1;
        c.password_hashing.parallelism = 1;
        if let Some(storage) = &storage {
            let s3 = storage.config();
            c.storage.endpoint = s3.endpoint.clone();
            c.storage.region = s3.region.clone();
            c.storage.bucket = s3.bucket.clone();
            c.storage.force_path_style = s3.force_path_style;
            c.storage.access_key_id = s3.access_key_id.clone();
            c.storage.secret_access_key = s3.secret_access_key.clone();
            c.storage.cdn_base_url = storage.public_base_url();
        }
        // Poll fast, so tests that wait for the relay do not wait a second per hop.
        c.outbox.poll_interval_milliseconds = 20;
        c.outbox.token_key = Some("a-test-outbox-token-key-of-32-bytes!".to_string().into());
        c.email.provider = EmailProvider::Resend;
        c.email.resend = Some(ResendSettings {
            base_url: email_server.uri(),
            api_key: "test".to_string().into(),
            timeout_milliseconds: 10_000,
        });
        change(&mut c);
        c
    };

    Lazy::force(&TRACING);

    let application: Application = Application::build(configuration.clone())
        .await
        .expect("Failed to build application.");

    let address = format!("http://127.0.0.1:{}", application.port());

    // The server runs until the test's runtime shuts down; nothing waits on its handle.
    drop(tokio::spawn(application.run()));

    // Wait for the server to be ready before proceeding
    let client = reqwest::Client::new();
    for _ in 0..50 {
        if let Ok(resp) = client.get(format!("{address}/health")).send().await
            && resp.status().is_success()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    TestApp {
        address,
        test_db: database,
        configuration,
        email_server,
        storage,
    }
}

/// A Ministack whose bucket anyone can read objects from, like a CDN in front of it.
async fn spawn_public_storage() -> TestStorage {
    let storage = spawn_storage().await;
    let policy = serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": ["*"]},
            "Action": ["s3:GetObject"],
            "Resource": [format!("arn:aws:s3:::{BUCKET}/*")],
        }],
    });
    storage
        .admin()
        .put_bucket_policy()
        .bucket(BUCKET)
        .policy(policy.to_string())
        .send()
        .await
        .expect("Failed to make the test bucket public");
    storage
}
