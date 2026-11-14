use crate::conf::test_db::spawn_db;

/// SQLSTATE `insufficient_privilege`.
const INSUFFICIENT_PRIVILEGE: &str = "42501";

fn sqlstate(err: sqlx::Error) -> Option<String> {
    err.as_database_error()
        .and_then(|e| e.code().map(|c| c.to_string()))
}

#[tokio::test]
async fn the_runtime_role_cannot_delete_subscribers() {
    let db = spawn_db().await;

    let err = sqlx::query("DELETE FROM subscribers")
        .execute(&db.runtime_pool())
        .await
        .expect_err("the runtime role must not be able to delete subscribers");

    assert_eq!(sqlstate(err).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
}

#[tokio::test]
async fn the_runtime_role_cannot_create_tables() {
    let db = spawn_db().await;

    let err = sqlx::query("CREATE TABLE t(id int)")
        .execute(&db.runtime_pool())
        .await
        .expect_err("the runtime role must not be able to create tables");

    assert_eq!(sqlstate(err).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
}

#[tokio::test]
async fn the_owner_pool_can_read_every_table() {
    let db = spawn_db().await;

    sqlx::query("SELECT count(*) FROM subscriptions")
        .fetch_one(&db.pool())
        .await
        .expect("the owner pool must be able to read subscriptions");
}
