use crate::conf::test_db::{TestDb, spawn_db};
use jarida_lib::app::application::Application;
use jarida_lib::app::config::settings::get_configuration;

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

    /// Performs cleanup operations for the application.
    ///
    /// This asynchronous function is responsible for releasing resources that were
    /// used by the application. It specifically cleans up the test database by
    /// invoking its `cleanup` method.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use your_module::YourStruct;
    ///
    /// #[tokio::main]
    /// async fn main() {
    ///     let app = YourStruct::new();
    ///     app.cleanup().await;
    /// }
    /// ```
    ///
    /// # Remarks
    ///
    /// Make sure to call this function before shutting down the application to
    /// ensure all resources are properly released.
    ///
    /// # Asynchronous Behavior
    ///
    /// This function is `async` and should be awaited to complete the cleanup
    /// process.
    ///
    /// # Errors
    ///
    /// Any errors occurring during the cleanup operation will propagate from the
    /// `test_db.cleanup()` method.
    pub async fn cleanup(self) {
        // cleanup resources used by the application
        self.test_db.cleanup().await
    }
}

pub async fn spawn_app() -> TestApp {
    let configuration = {
        let mut c = get_configuration().expect("Failed to read configuration.");
        c.application.port = 0;
        c
    };

    let database = spawn_db().await;

    let application: Application = Application::build(configuration.clone())
        .await
        .expect("Failed to build application.");

    let address = format!("http://127.0.0.1:{}", application.port());

    let _ = tokio::spawn(application.run());

    // Wait for the server to be ready before proceeding
    let client = reqwest::Client::new();
    for _ in 0..50 {
        if let Ok(resp) = client.get(&format!("{}/health", &address)).send().await {
            if resp.status().is_success() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    TestApp {
        address,
        test_db: database,
    }
}
