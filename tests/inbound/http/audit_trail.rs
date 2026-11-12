use crate::conf::test_db::spawn_db;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// SQLSTATE `insufficient_privilege`.
const INSUFFICIENT_PRIVILEGE: &str = "42501";

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

const INSERT_EVENT: &str = "INSERT INTO audit_events \
    (id, occurred_at, actor_kind, action, resource_type, resource_id) \
    VALUES ($1, now(), 'cli', 'test.happened', 'test', 'resource-1')";

fn sqlstate(err: sqlx::Error) -> Option<String> {
    err.as_database_error()
        .and_then(|e| e.code().map(|c| c.to_string()))
}

async fn insert_event(pool: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(INSERT_EVENT)
        .bind(id)
        .execute(pool)
        .await
        .expect("Failed to insert an audit event");
    id
}

async fn unmatched_count(pool: &PgPool) -> usize {
    sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(pool)
        .await
        .expect("Failed to run the detection query")
        .len()
}

#[tokio::test]
async fn runtime_role_cannot_rewrite_audit_events() {
    let db = spawn_db().await;
    let runtime = db.runtime_pool();

    insert_event(&runtime).await;

    for statement in [
        "UPDATE audit_events SET action = 'x'",
        "DELETE FROM audit_events",
        "TRUNCATE audit_events",
    ] {
        let err = sqlx::query(statement)
            .execute(&runtime)
            .await
            .expect_err(statement);
        assert_eq!(
            sqlstate(err).as_deref(),
            Some(INSUFFICIENT_PRIVILEGE),
            "{statement}"
        );
    }
}

#[tokio::test]
async fn runtime_role_cannot_touch_change_records() {
    let db = spawn_db().await;
    let runtime = db.runtime_pool();

    for statement in [
        "SELECT * FROM change_records",
        "INSERT INTO change_records(table_name, operation) VALUES ('t', 'UPDATE')",
        "ALTER TABLE audit_events DISABLE TRIGGER ALL",
    ] {
        let err = sqlx::query(statement)
            .execute(&runtime)
            .await
            .expect_err(statement);
        assert_eq!(
            sqlstate(err).as_deref(),
            Some(INSUFFICIENT_PRIVILEGE),
            "{statement}"
        );
    }
}

#[tokio::test]
async fn tampering_with_an_audit_event_is_recorded() {
    let db = spawn_db().await;
    let owner = db.pool();

    let id = insert_event(&owner).await;
    sqlx::query("UPDATE audit_events SET action = 'tampered' WHERE id = $1")
        .bind(id)
        .execute(&owner)
        .await
        .unwrap();

    let rows = sqlx::query("SELECT table_name, operation, db_user, row_id FROM change_records")
        .fetch_all(&owner)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("table_name"), "audit_events");
    assert_eq!(rows[0].get::<String, _>("operation"), "UPDATE");
    assert_eq!(rows[0].get::<String, _>("db_user"), "postgres");
    assert_eq!(rows[0].get::<String, _>("row_id"), id.to_string());
}

#[tokio::test]
async fn a_change_with_no_audit_event_is_reported() {
    let db = spawn_db().await;
    let owner = db.pool();

    let id = insert_event(&owner).await;
    sqlx::query("UPDATE audit_events SET action = 'tampered' WHERE id = $1")
        .bind(id)
        .execute(&owner)
        .await
        .unwrap();

    let rows = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&owner)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("row_id"), id.to_string());
}

#[tokio::test]
async fn a_change_with_an_audit_event_is_not_reported() {
    let db = spawn_db().await;
    let owner = db.pool();

    let existing = insert_event(&owner).await;

    let mut tx = owner.begin().await.unwrap();
    sqlx::query(INSERT_EVENT)
        .bind(Uuid::new_v4())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE audit_events SET action = 'tampered' WHERE id = $1")
        .bind(existing)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM change_records")
        .fetch_one(&owner)
        .await
        .unwrap();
    assert_eq!(recorded, 1, "the change must have been recorded");
    assert_eq!(unmatched_count(&owner).await, 0);
}

#[tokio::test]
async fn migration_changes_are_not_reported() {
    let db = spawn_db().await;
    let owner = db.pool();

    let id = insert_event(&owner).await;

    let mut tx = owner.begin().await.unwrap();
    sqlx::query("SELECT set_config('jarida.actor', 'migration:test', true)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE audit_events SET action = 'migrated' WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM change_records")
        .fetch_one(&owner)
        .await
        .unwrap();
    assert_eq!(recorded, 1, "the change must have been recorded");
    assert_eq!(unmatched_count(&owner).await, 0);
}
