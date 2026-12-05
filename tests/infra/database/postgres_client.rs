use crate::conf::test_db::spawn_db;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
enum OperationError {
    #[error("expected operation failure")]
    ExpectedFailure,
    #[error(transparent)]
    Postgres(#[from] anyhow::Error),
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

#[tokio::test]
async fn execute_in_transaction_commits_successful_operation() {
    let db = spawn_db().await;
    let client = PostgresClient::new(&db.db_settings()).expect("Failed to build a client");
    let subscriber_id = Uuid::new_v4();

    let result = client
        .execute_in_transaction(|transaction| {
            Box::pin(async move {
                sqlx::query("INSERT INTO subscribers (id, name, email) VALUES ($1, $2, $3)")
                    .bind(subscriber_id)
                    .bind("Commit Subscriber")
                    .bind("commit@example.com")
                    .execute(&mut **transaction)
                    .await?;

                Ok::<_, anyhow::Error>("operation completed")
            })
        })
        .await
        .expect("The transaction should succeed");

    assert_eq!(result, "operation completed");

    let subscriber = sqlx::query("SELECT name, email FROM subscribers WHERE id = $1")
        .bind(subscriber_id)
        .fetch_one(&db.pool())
        .await
        .expect("The subscriber should be committed");
    assert_eq!(subscriber.get::<String, _>("name"), "Commit Subscriber");
    assert_eq!(subscriber.get::<String, _>("email"), "commit@example.com");
}

#[tokio::test]
async fn execute_in_transaction_rolls_back_operation_errors() {
    let db = spawn_db().await;
    let client = PostgresClient::new(&db.db_settings()).expect("Failed to build a client");
    let first_subscriber_id = Uuid::new_v4();
    let second_subscriber_id = Uuid::new_v4();

    let result = client
        .execute_in_transaction(|transaction| {
            Box::pin(async move {
                sqlx::query("INSERT INTO subscribers (id, name, email) VALUES ($1, $2, $3)")
                    .bind(first_subscriber_id)
                    .bind("First Rollback Subscriber")
                    .bind("first-rollback@example.com")
                    .execute(&mut **transaction)
                    .await?;

                sqlx::query("INSERT INTO subscribers (id, name, email) VALUES ($1, $2, $3)")
                    .bind(second_subscriber_id)
                    .bind("Second Rollback Subscriber")
                    .bind("second-rollback@example.com")
                    .execute(&mut **transaction)
                    .await?;

                Err::<(), _>(OperationError::ExpectedFailure)
            })
        })
        .await;

    assert!(matches!(result, Err(OperationError::ExpectedFailure)));

    let subscriber_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM subscribers WHERE id IN ($1, $2)")
            .bind(first_subscriber_id)
            .bind(second_subscriber_id)
            .fetch_one(&db.pool())
            .await
            .expect("The subscriber count should be queryable");
    assert_eq!(subscriber_count, 0);
}
