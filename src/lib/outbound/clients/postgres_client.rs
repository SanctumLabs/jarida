use anyhow::Context;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgConnection, PgPool};
use std::str::FromStr;

/// `PostgresClient` is a struct that represents a client for interacting with a PostgreSQL database.
///
/// This client knows how to speak 'postgres' and thus database internals should be configured here
#[derive(Debug, Clone)]
pub struct PostgresClient {
    pool: PgPool,
    // executor: &'a mut PgConnection,
}

impl PostgresClient {
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn new(connection_str: &str) -> Result<Self, anyhow::Error> {
        let pool = PgPool::connect_with(
            PgConnectOptions::from_str(connection_str)
                .with_context(|| format!("invalidate database path {}", connection_str))
                .unwrap(),
        )
        .await
        .with_context(|| {
            format!(
                "failed to initialize database connection to {}",
                connection_str
            )
        })?;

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
