use jarida_lib::app::config::database_settings::DatabaseSettings;
use jarida_lib::app::config::settings::get_configuration;
use secrecy::ExposeSecret;
use sqlx::{AssertSqlSafe, PgPool};
use std::sync::Arc;
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt};

/// The role that owns the schema and runs the migrations.
const OWNER_USER: &str = "postgres";
const OWNER_PASSWORD: &str = "postgres";
/// The restricted role the application connects as at runtime.
const RUNTIME_ROLE: &str = "jarida_app";

/// Lightweight DB-only test context (no HTTP server).
/// Use this for use-case tests that only need a database.
///
/// Each `TestDb` owns its own Postgres container, so tests are isolated from each other.
/// The container is stopped when the last clone of the `TestDb` is dropped.
///
/// Two roles connect to it: the owner (superuser, runs the migrations) and `jarida_app`
/// (the runtime role the application runs as, which owns nothing).
#[derive(Debug, Clone)]
pub struct TestDb {
    owner_pool: PgPool,
    runtime_pool: PgPool,
    runtime_settings: DatabaseSettings,
    _container: Arc<ContainerAsync<Postgres>>,
}

impl TestDb {
    /// Returns a clone of the owner (superuser) pool, for asserting on rows.
    pub fn pool(&self) -> PgPool {
        self.owner_pool.clone()
    }

    /// Returns a clone of the pool connected as the runtime role `jarida_app`.
    pub fn runtime_pool(&self) -> PgPool {
        self.runtime_pool.clone()
    }

    /// Runtime-role settings pointing at this test database, for wiring the application under test.
    pub fn db_settings(&self) -> DatabaseSettings {
        self.runtime_settings.clone()
    }
}

/// Spawn a DB-only test context: starts a Postgres container, creates the `jarida_app` role the
/// way provisioning does, and runs the migrations as the owner. Does NOT start a HTTP server.
/// Much lighter than `spawn_app()`.
pub async fn spawn_db() -> TestDb {
    let mut runtime_settings = get_configuration()
        .expect("Failed to read configuration.")
        .database;
    assert_eq!(
        runtime_settings.username, RUNTIME_ROLE,
        "database.username must be the runtime role `{RUNTIME_ROLE}`"
    );

    let container = Postgres::default()
        .with_db_name(runtime_settings.name.as_str())
        .with_user(OWNER_USER)
        .with_password(OWNER_PASSWORD)
        .with_tag("17-alpine")
        .start()
        .await
        .expect("Failed to start Postgres container");

    runtime_settings.host = container
        .get_host()
        .await
        .expect("Failed to get container host")
        .to_string();
    runtime_settings.port = container
        .get_host_port_ipv4(5432)
        .await
        .expect("Failed to get container port");

    let mut owner_settings = runtime_settings.clone();
    owner_settings.username = OWNER_USER.to_string();
    owner_settings.password = OWNER_PASSWORD.to_string().into();

    let owner_pool = PgPool::connect_with(owner_settings.connect_options())
        .await
        .expect("Failed to connect to Postgres as the owner.");

    // Provisioning creates the runtime role; migrations only grant to it.
    // DDL cannot bind parameters; the password is quote-escaped and comes from our own config.
    sqlx::query(AssertSqlSafe(format!(
        "CREATE ROLE {RUNTIME_ROLE} LOGIN PASSWORD '{}'",
        runtime_settings
            .password
            .expose_secret()
            .replace('\'', "''")
    )))
    .execute(&owner_pool)
    .await
    .expect("Failed to create the runtime role");

    sqlx::migrate!("./migrations")
        .run(&owner_pool)
        .await
        .expect("Failed to migrate the database");

    let runtime_pool = PgPool::connect_with(runtime_settings.connect_options())
        .await
        .expect("Failed to connect to Postgres as the runtime role.");

    TestDb {
        owner_pool,
        runtime_pool,
        runtime_settings,
        _container: Arc::new(container),
    }
}
