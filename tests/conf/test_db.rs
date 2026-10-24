use jarida_lib::app::config::database_settings::DatabaseSettings;
use jarida_lib::app::config::settings::get_configuration;
use secrecy::ExposeSecret;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt};
use uuid::Uuid;

/// Lightweight DB-only test context (no HTTP server).
/// Use this for use-case tests that only need a database.
#[derive(Debug, Clone)]
pub struct TestDb {
    db_pool: PgPool,
}

impl TestDb {
    pub fn pool(&self) -> PgPool {
        self.db_pool.clone()
    }

    pub async fn cleanup(self) {
        let db_name = self
            .db_pool
            .connect_options()
            .get_database()
            .unwrap()
            .to_string();
        self.db_pool.close().await;

        let config = get_configuration().expect("Failed to read configuration");
        let maintenance_settings = DatabaseSettings {
            database_name: "postgres".to_string(),
            ..config.database
        };

        let mut connection = PgConnection::connect_with(&maintenance_settings.connect_options())
            .await
            .expect("Failed to connect to Postgres");

        connection
            .execute(sqlx::query(r#"DROP DATABASE $1 WITH (FORCE);"#).bind(db_name))
            .await
            .expect("Failed to drop database");
    }

    pub fn db_settings(&self) -> DatabaseSettings {
        let config = get_configuration().expect("Failed to read configuration");
        DatabaseSettings {
            database_name: self
                .db_pool
                .connect_options()
                .get_database()
                .unwrap()
                .to_string(),
            ..config.database
        }
    }
}

/// Spawn a DB-only test context: creates an isolated database
/// but does NOT start an HTTP server. Much lighter than `spawn_app()`.
pub async fn spawn_db() -> TestDb {
    // LazyLock::force(&TRACING);
    let mut settings = get_configuration().expect("Failed to read configuration.");

    let postgres_database_container = start_postgres_database_container(&settings.database).await;

    let configuration = {
        settings.database.port = postgres_database_container
            .get_host_port_ipv4(settings.database.port)
            .await
            .unwrap();
        settings
    };

    let db_pool = configure_postgres_database(&configuration.database).await;

    TestDb { db_pool }
}

async fn configure_postgres_database(settings: &DatabaseSettings) -> PgPool {
    let mut connection = PgConnection::connect_with(&settings.connect_options())
        .await
        .expect("Failed to connect to database");

    connection
        .execute(sqlx::query(r#"CREATE DATABASE "{}";"#).bind(&settings.database_name))
        .await
        .expect("Failed to create database.");

    //Migrate the database
    let connection_pool = PgPool::connect_with(settings.connect_options())
        .await
        .expect("Failed to connect Postgres.");

    sqlx::migrate!("./migrations")
        .run(&connection_pool)
        .await
        .expect("Failed to migrate the database");

    connection_pool
}

async fn start_postgres_database_container(
    settings: &DatabaseSettings,
) -> ContainerAsync<Postgres> {
    let postgres_database = Postgres::default()
        .with_db_name(settings.database_name.as_str())
        .with_user(settings.username.as_str())
        .with_password(settings.password.expose_secret());

    postgres_database.start().await.unwrap()
}
