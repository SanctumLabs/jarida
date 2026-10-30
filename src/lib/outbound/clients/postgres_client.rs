use crate::app::config::database_settings::DatabaseSettings;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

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

    /// Creates a [`PgPool`] with "lazy" connection logic.
    ///
    /// Lazy connections do not attempt to connect until the pool is first used,
    /// allowing the application to start even if the database is momentarily unavailable.
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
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
