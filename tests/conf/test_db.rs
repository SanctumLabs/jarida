use jarida_lib::app::config::database_settings::DatabaseSettings;
use jarida_lib::app::config::settings::get_configuration;
use secrecy::ExposeSecret;
use sqlx::PgPool;
use std::sync::Arc;
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::ContainerAsync;
use testcontainers_modules::testcontainers::runners::AsyncRunner;

/// Lightweight DB-only test context (no HTTP server).
/// Use this for use-case tests that only need a database.
///
/// Each `TestDb` owns its own Postgres container, so tests are isolated from each other.
/// The container is stopped when the last clone of the `TestDb` is dropped.
#[derive(Debug, Clone)]
pub struct TestDb {
    db_pool: PgPool,
    settings: DatabaseSettings,
    _container: Arc<ContainerAsync<Postgres>>,
}

impl TestDb {
    /// Returns a clone to the database pool this test database is connected to.
    pub fn pool(&self) -> PgPool {
        self.db_pool.clone()
    }

    /// Settings pointing at this test database, for wiring the application under test.
    pub fn db_settings(&self) -> DatabaseSettings {
        self.settings.clone()
    }
}

/// Spawn a DB-only test context: starts a Postgres container and runs the migrations,
/// but does NOT start a HTTP server. Much lighter than `spawn_app()`.
pub async fn spawn_db() -> TestDb {
    let mut settings = get_configuration()
        .expect("Failed to read configuration.")
        .database;

    let container = Postgres::default()
        .with_db_name(settings.name.as_str())
        .with_user(settings.username.as_str())
        .with_password(settings.password.expose_secret())
        .start()
        .await
        .expect("Failed to start Postgres container");

    settings.host = container
        .get_host()
        .await
        .expect("Failed to get container host")
        .to_string();
    settings.port = container
        .get_host_port_ipv4(5432)
        .await
        .expect("Failed to get container port");

    let db_pool = PgPool::connect_with(settings.connect_options())
        .await
        .expect("Failed to connect to Postgres.");

    sqlx::migrate!("./migrations")
        .run(&db_pool)
        .await
        .expect("Failed to migrate the database");

    TestDb {
        db_pool,
        settings,
        _container: Arc::new(container),
    }
}
