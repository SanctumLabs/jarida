use crate::conf::test_db::{TestDb, spawn_db};
use jarida_lib::app::application::Application;
use jarida_lib::app::config::settings::get_configuration;
use jarida_lib::infra::telemetry::logging::{get_logger_subscriber, init_logger_subscriber};
use once_cell::sync::Lazy;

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
        c.database = database.db_settings();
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
    }
}
