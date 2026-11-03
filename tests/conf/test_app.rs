use crate::conf::test_db::{TestDb, spawn_db};
use jarida_lib::app::application::Application;
use jarida_lib::app::config::settings::{Settings, get_configuration};
use jarida_lib::infra::telemetry::logging::setup_logging;
use once_cell::sync::Lazy;

// Ensure that the `tracing` stack is only initialised once using `once_cell`
static TRACING: Lazy<Settings> = Lazy::new(|| {
    let config = get_configuration().expect("Failed to load configuration.");
    setup_logging(config.clone());
    config
});

#[derive(Debug)]
pub struct TestApp {
    address: String,
    test_db: TestDb,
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
}

pub async fn spawn_app() -> TestApp {
    let database = spawn_db().await;

    let configuration = {
        let mut c = get_configuration().expect("Failed to read configuration.");
        c.application.port = 0;
        c.application.name = "jarida-test".to_string();
        c.database = database.db_settings();
        c.telemetry.level = "debug".to_string();
        c
    };

    // All other invocations will instead skip execution.
    // Ensure that the `tracing` stack is only initialised once using `once_cell`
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
    }
}
