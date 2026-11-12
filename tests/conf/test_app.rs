use crate::conf::test_db::{TestDb, spawn_db};
use jarida_lib::app::application::Application;
use jarida_lib::app::config::email_settings::{EmailProvider, ResendSettings};
use jarida_lib::app::config::settings::{Settings, get_configuration};
use jarida_lib::infra::telemetry::logging::{get_logger_subscriber, init_logger_subscriber};
use once_cell::sync::Lazy;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The subject of every Invite email the application sends.
const INVITE_SUBJECT: &str = "You have been invited to administer Jarida";
/// An Invite Token is 64 lowercase hex characters.
const INVITE_TOKEN_LEN: usize = 64;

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

    /// The Invite Tokens in the Invite emails sent so far, oldest first. Invite Tokens are stored
    /// only as digests, so the emails are the one place a test can read them.
    pub async fn invite_tokens(&self) -> Vec<String> {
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
                Some(invite_token_in(text))
            })
            .collect()
    }
}

/// The token in the `token=<64 hex>` query parameter of the invite link in `text`.
fn invite_token_in(text: &str) -> String {
    let (_, after) = text
        .split_once("token=")
        .expect("The invite email has no token.");
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    assert_eq!(
        token.len(),
        INVITE_TOKEN_LEN,
        "unexpected invite token: {token}"
    );
    token
}

pub async fn spawn_app() -> TestApp {
    let database = spawn_db().await;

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
        c.email.provider = EmailProvider::Resend;
        c.email.resend = Some(ResendSettings {
            base_url: email_server.uri(),
            api_key: "test".to_string().into(),
            timeout_milliseconds: 10_000,
        });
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
    }
}
