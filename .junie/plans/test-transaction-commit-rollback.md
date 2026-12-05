---
sessionId: session-261116-073326-1otr
---

# Requirements

### Scope
Add real-Postgres integration tests for `PostgresClient::execute_in_transaction` directly. Leave the incomplete `insert_owner` caller and all production code unchanged.

- A successful operation returns its value and commits its writes.
- An operation error is returned unchanged and all preceding writes are rolled back.
- Report compilation or Docker blockers honestly; do not claim tests passed if they cannot run.

# Technical Design

### Approach
Use `tests/conf/test_db.rs::spawn_db` to start an isolated migrated Postgres container per test. Construct `PostgresClient` from `db.db_settings()` so operations use `jarida_app`; independently query `db.pool()` after completion to verify persisted or absent rows. Insert ordinary `subscribers` rows with runtime `sqlx::query` calls; no migration or SQLx metadata changes are needed.

For rollback, insert multiple rows and then return a recognizable typed test error with `From<anyhow::Error>`; match that exact variant and verify neither row persists. Keep the existing incomplete callback in `src/lib/outbound/datastore/access_datastore.rs` untouched; its missing `Result` return currently blocks compilation.

### Files
- Add `tests/infra/mod.rs` and `tests/infra/postgres_client.rs` for helper integration tests.
- Register `mod infra;` in `tests/integration.rs`.

```mermaid
graph LR
    Test --> Helper[PostgresClient]
    Helper --> DB[Postgres]
    Test -->|verify rows| DB
```

# Testing

### Validation
- Assert the returned success value and committed row from an independent pool connection.
- Assert the exact typed operation error and absence of every row written before it.
- Attempt `SQLX_OFFLINE=true cargo test --test integration postgres_client` with Docker available, and run `cargo fmt --all --check`.
- If the unchanged caller prevents compilation, report the failure and leave the tests unverified until that caller is repaired.

# Delivery Steps

### ✓ Step 1: Add helper commit integration coverage
A direct integration test specifies that successful operations commit their writes and return their value.

- Register `tests/infra` in `tests/integration.rs` and add a `postgres_client` test module.
- Use `spawn_db()` and a runtime-role `PostgresClient` to insert a Subscriber inside the helper.
- Assert the returned value and independently read the committed row using the owner pool.
- Attempt the focused integration test; record any existing compilation blocker without modifying production code.

### ✓ Step 2: Add helper rollback integration coverage
A direct integration test specifies that an operation error rolls back all preceding writes and is preserved.

- Add a recognizable typed test error that supports conversion from `anyhow::Error`.
- Insert multiple Subscriber rows within the transaction, return the typed error, and assert the exact error variant.
- Query through the owner pool and verify that none of the inserted rows remains.
- Attempt the focused integration tests and formatting check; report compilation or Docker failures rather than claiming success.