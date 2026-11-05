use crate::app::config::database_settings::DatabaseSettings;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// A client's connection to the datastore backing it, for liveness/readiness checks.
///
/// Implementors must actually probe the connection, not just inspect in-memory state: a lazily
/// created client that has never connected looks the same as a healthy one until it is used.
pub trait HealthCheckPort: Send + Sync + Clone + 'static {
    /// Asynchronously checks that the connection backing this client can still be used.
    fn health_check(&self) -> impl Future<Output = Result<(), anyhow::Error>> + Send;
}

/// `PostgresClient` is a struct that represents a client for interacting with a PostgreSQL database.
///
/// This client knows how to speak 'postgres' and thus database internals should be configured here
#[derive(Debug, Clone)]
pub struct PostgresClient {
    pool: PgPool,
    // executor: &'a mut PgConnection,
}

impl PostgresClient {
    /// Creates a new instance of [`PostgresClient`] with "lazy" connection logic.
    ///
    /// Lazy connections do not attempt to connect until the pool is first used,
    /// allowing the application to start even if the database is momentarily unavailable.
    pub fn new(configuration: &DatabaseSettings) -> Result<Self, anyhow::Error> {
        let pool = PgPoolOptions::new().connect_lazy_with(configuration.connect_options());

        Ok(Self { pool })
    }

    /// Retrieves the database pool
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    // TODO: implement a convenient function that wraps executions in transactions
    // /// Wrap a function in a transaction
    // pub async fn execute_in_tx(&self, execution: fn() -> ()) -> Result<(), anyhow::Error> {
    //     let tx = &self.pool.begin().await.context("");
    //
    //     execution().await?;
    //
    //     tx.commit()
    //         .await
    //         .context()?;
    // }
}

impl HealthCheckPort for PostgresClient {
    /// Runs a trivial query against the pool, so a lazily created pool that has never connected,
    /// or a database that has gone away, is caught rather than reported healthy.
    async fn health_check(&self) -> Result<(), anyhow::Error> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }
}
