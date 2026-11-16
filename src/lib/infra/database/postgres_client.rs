use crate::app::config::database_settings::DatabaseSettings;
use anyhow::Context;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, Transaction};
use std::pin::Pin;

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

    /// Begins a new PostgreSQL transaction from the connection pool.
    ///
    /// Returns an active [`Transaction`] on success. If the transaction cannot be
    /// started, the error is wrapped with additional context indicating that starting
    /// the transaction failed. Since this transaction is started manually, make sure to always
    /// commit or rollback the transaction. [`PostgresClient::rollback_transaction`] to rollback the
    /// transaction or [`PostgresClient::commit_transaction`] to commit the transaction.
    pub async fn begin_transaction(&self) -> Result<Transaction<'static, Postgres>, anyhow::Error> {
        self.pool
            .begin()
            .await
            .context("failed to start a transaction")
    }

    /// Commits the provided PostgreSQL transaction.
    ///
    /// This method consumes the given transaction and attempts to commit it asynchronously.
    /// If committing the transaction fails, the returned error is annotated with additional
    /// context: `"failed to commit transaction"`.
    ///
    /// # Errors
    ///
    /// Returns an [`anyhow::Error`] if the transaction commit operation fails.
    pub async fn commit_transaction(
        &self,
        transaction: Transaction<'static, Postgres>,
    ) -> Result<(), anyhow::Error> {
        transaction
            .commit()
            .await
            .context("failed to commit transaction")
    }

    /// Rolls back the provided PostgreSQL transaction.
    ///
    /// Consumes the transaction and asynchronously attempts to roll it back.
    /// If the rollback fails, the returned error is annotated with additional context.
    ///
    /// # Errors
    ///
    /// Returns an error if the underlying database rollback operation fails.
    pub async fn rollback_transaction(
        &self,
        transaction: Transaction<'static, Postgres>,
    ) -> Result<(), anyhow::Error> {
        transaction
            .rollback()
            .await
            .context("failed to rollback transaction")
    }

    /// Executes an operation in a transaction, performing the rollback if the operation fails and
    /// committing the transaction if it succeeds.
    pub async fn execute_in_transaction<T, E, F>(&self, execution: F) -> Result<T, E>
    where
        T: Send,
        E: From<anyhow::Error> + Send,
        F: for<'tx> FnOnce(
                &'tx mut Transaction<'static, Postgres>,
            ) -> Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'tx>>
            + Send,
    {
        let mut transaction = self.begin_transaction().await.map_err(E::from)?;

        match execution(&mut transaction).await {
            Ok(result) => {
                self.commit_transaction(transaction)
                    .await
                    .map_err(E::from)?;
                Ok(result)
            }
            Err(err) => {
                if let Err(rollback_err) = self.rollback_transaction(transaction).await {
                    tracing::error!(error = %rollback_err, "transaction rollback failed");
                };
                Err(err)
            }
        }
    }
}

impl HealthCheckPort for PostgresClient {
    /// Runs a trivial query against the pool, so a lazily created pool that has never connected,
    /// or a database that has gone away, is caught rather than reported healthy.
    async fn health_check(&self) -> Result<(), anyhow::Error> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }
}
