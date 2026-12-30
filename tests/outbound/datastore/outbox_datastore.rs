//! The Postgres adapter for the outbox datastore port, run as the runtime role `jarida_app`.
//! Rows are arranged and read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use chrono::TimeDelta;
use claims::{assert_matches, assert_ok};
use jarida_lib::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
use jarida_lib::domain::outbox::ports::outbox_stats::OutboxStatsPort;
use jarida_lib::domain::outbox::values::encoded_payload::EncodedPayload;
use jarida_lib::domain::outbox::values::enums::Completion;
use jarida_lib::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
use jarida_lib::domain::outbox::values::outbox_kind::OutboxKind;
use jarida_lib::domain::outbox::values::outbox_stats::OutboxStats;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::outbox_datastore::{OutboxDatastore, insert_outbox_message};
use sqlx::Row;
use std::collections::HashSet;
use uuid::Uuid;

fn store(db: &TestDb) -> OutboxDatastore {
    OutboxDatastore::new(PostgresClient::new(&db.db_settings()).expect("Failed to build a client"))
}

fn payload() -> EncodedPayload {
    EncodedPayload {
        version: 1,
        json: r#"{"hello":"world"}"#.to_string(),
    }
}

/// Records a due, pending message through the helper every context datastore calls.
async fn record(db: &TestDb, kind: OutboxKind, subject_id: Uuid) -> OutboxMessageId {
    let id = OutboxMessageId::new();
    let mut tx = db.pool().begin().await.expect("Failed to begin.");
    insert_outbox_message(&mut tx, &id, kind, subject_id, &payload())
        .await
        .expect("Failed to insert.");
    tx.commit().await.expect("Failed to commit.");
    id
}

async fn exec(db: &TestDb, sql: &str, id: OutboxMessageId) {
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id.as_uuid())
        .execute(&db.pool())
        .await
        .expect("Failed to update.");
}

/// Holds four connections open at once, so the pool has them ready.
async fn hold_connections(pool: &sqlx::PgPool) -> Vec<sqlx::pool::PoolConnection<sqlx::Postgres>> {
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(pool.acquire().await.expect("Failed to acquire."));
    }
    held
}

const LEASE: TimeDelta = TimeDelta::seconds(120);

#[tokio::test]
async fn inserting_stores_the_payload_and_the_kinds_priority() {
    let db = spawn_db().await;
    let subject = Uuid::new_v4();
    let id = record(&db, OutboxKind::AdminInvite, subject).await;

    let row = sqlx::query(
        "SELECT kind, payload::text AS p, payload_version, subject_id, priority, status, attempts \
         FROM outbox_messages WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_one(&db.pool())
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("kind"), "admin_invite");
    let stored: serde_json::Value = serde_json::from_str(&row.get::<String, _>("p")).unwrap();
    assert_eq!(stored, serde_json::json!({"hello": "world"}));
    assert_eq!(row.get::<i16, _>("payload_version"), 1);
    assert_eq!(row.get::<Uuid, _>("subject_id"), subject);
    assert_eq!(row.get::<i16, _>("priority"), 0);
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert_eq!(row.get::<i32, _>("attempts"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_claims_get_disjoint_rows() {
    let db = spawn_db().await;
    for _ in 0..20 {
        record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    }
    let client = PostgresClient::new(&db.db_settings()).expect("Failed to build a client");
    // Warm four pool connections so the claims do not queue behind connecting.
    let warm = hold_connections(client.pool()).await;
    drop(warm);
    let store = OutboxDatastore::new(client);

    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let store = store.clone();
        let barrier = barrier.clone();
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            store.claim_due(5, LEASE, &OutboxKind::ALL).await.unwrap()
        }));
    }
    let mut ids = HashSet::new();
    let mut total = 0;
    for handle in handles {
        for message in handle.await.unwrap() {
            assert_eq!(message.attempts, 1);
            ids.insert(message.id);
            total += 1;
        }
    }

    assert_eq!(total, 20);
    assert_eq!(ids.len(), 20);
    let attempts: Vec<i32> = sqlx::query_scalar("SELECT attempts FROM outbox_messages")
        .fetch_all(&db.pool())
        .await
        .unwrap();
    assert!(attempts.iter().all(|a| *a == 1));
}

#[tokio::test]
async fn a_claim_returns_the_row_as_recorded() {
    let db = spawn_db().await;
    let subject = Uuid::new_v4();
    let id = record(&db, OutboxKind::PublisherVerified, subject).await;

    let claimed = store(&db)
        .claim_due(10, LEASE, &OutboxKind::ALL)
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
    let message = &claimed[0];
    assert_eq!(message.id, id);
    assert_eq!(message.kind, OutboxKind::PublisherVerified);
    assert_eq!(message.subject_id, subject);
    assert_eq!(message.attempts, 1);
    assert_eq!(message.payload.version, 1);
    let json: serde_json::Value = serde_json::from_str(&message.payload.json).unwrap();
    assert_eq!(json, serde_json::json!({"hello": "world"}));
    let stored_claim: Uuid =
        sqlx::query_scalar("SELECT claim_id FROM outbox_messages WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_one(&db.pool())
            .await
            .unwrap();
    assert_eq!(stored_claim, message.claim_id.as_uuid());
}

#[tokio::test]
async fn a_claim_skips_leased_future_and_unknown_kinds() {
    let db = spawn_db().await;
    let leased = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET locked_until = now() + interval '1 hour' WHERE id = $1",
        leased,
    )
    .await;
    let future = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET available_at = now() + interval '1 hour' WHERE id = $1",
        future,
    )
    .await;
    let other_kind = record(&db, OutboxKind::PublisherRejected, Uuid::new_v4()).await;
    let done = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET status = 'delivered' WHERE id = $1",
        done,
    )
    .await;
    let due = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let expired = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET locked_until = now() - interval '1 second' WHERE id = $1",
        expired,
    )
    .await;

    let claimed = store(&db)
        .claim_due(10, LEASE, &[OutboxKind::AdminInvite])
        .await
        .unwrap();

    let ids: HashSet<_> = claimed.iter().map(|m| m.id).collect();
    assert_eq!(ids, HashSet::from([due, expired]));
    assert!(!ids.contains(&other_kind));
}

#[tokio::test]
async fn claims_come_in_priority_then_due_order() {
    let db = spawn_db().await;
    let later = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let earlier = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let bulk = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET available_at = now() - interval '1 minute' WHERE id = $1",
        earlier,
    )
    .await;
    exec(
        &db,
        "UPDATE outbox_messages SET priority = 10, available_at = now() - interval '1 hour' WHERE id = $1",
        bulk,
    )
    .await;

    let store = store(&db);
    let first = store.claim_due(2, LEASE, &OutboxKind::ALL).await.unwrap();
    let mut first_ids: Vec<_> = first.iter().map(|m| m.id).collect();
    first_ids.sort();
    let mut expected = vec![later, earlier];
    expected.sort();
    assert_eq!(first_ids, expected);

    let one = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].id, bulk);

    // Order within a batch is not promised, so check the single-row pick of the two priority-0 rows.
    let db2 = spawn_db().await;
    let a = record(&db2, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let b = record(&db2, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db2,
        "UPDATE outbox_messages SET available_at = now() - interval '1 minute' WHERE id = $1",
        b,
    )
    .await;
    let picked = self::store(&db2)
        .claim_due(1, LEASE, &OutboxKind::ALL)
        .await
        .unwrap();
    assert_eq!(picked[0].id, b);
    assert_ne!(picked[0].id, a);
}

#[tokio::test]
async fn a_stale_completion_is_claim_lost() {
    let db = spawn_db().await;
    let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let store = store(&db);

    let first = store
        .claim_due(1, TimeDelta::zero(), &OutboxKind::ALL)
        .await
        .unwrap();
    let second = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();
    assert_eq!(first[0].id, id);
    assert_eq!(second[0].id, id);
    assert_ne!(first[0].claim_id, second[0].claim_id);

    let result = store
        .complete(&id, &first[0].claim_id, &Completion::Delivered)
        .await;

    assert_matches!(result, Err(CompleteError::ClaimLost));
    let row =
        sqlx::query("SELECT status, claim_id, completed_at FROM outbox_messages WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_one(&db.pool())
            .await
            .unwrap();
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert_eq!(
        row.get::<Option<Uuid>, _>("claim_id"),
        Some(second[0].claim_id.as_uuid())
    );
    assert!(
        row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("completed_at")
            .is_none()
    );

    assert_ok!(
        store
            .complete(&id, &second[0].claim_id, &Completion::Delivered)
            .await
    );
}

#[tokio::test]
async fn completing_with_an_unknown_claim_is_claim_lost() {
    let db = spawn_db().await;
    let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;

    let result = store(&db)
        .complete(&id, &ClaimId::new(), &Completion::Delivered)
        .await;

    assert_matches!(result, Err(CompleteError::ClaimLost));
}

#[tokio::test]
async fn completions_set_status_reason_and_clear_the_lease() {
    let db = spawn_db().await;
    let store = store(&db);

    for (completion, status, reason) in [
        (Completion::Delivered, "delivered", None),
        (Completion::Discarded("x".into()), "discarded", Some("x")),
        (Completion::Dead("y".into()), "dead", Some("y")),
    ] {
        let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
        let claimed = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();
        assert_ok!(store.complete(&id, &claimed[0].claim_id, &completion).await);

        let row = sqlx::query(
            "SELECT status, outcome_reason, completed_at IS NOT NULL AS done, \
             claim_id IS NULL AS no_claim, locked_until IS NULL AS no_lease \
             FROM outbox_messages WHERE id = $1",
        )
        .bind(id.as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
        assert_eq!(row.get::<String, _>("status"), status);
        assert_eq!(
            row.get::<Option<String>, _>("outcome_reason").as_deref(),
            reason
        );
        assert!(row.get::<bool, _>("done"));
        assert!(row.get::<bool, _>("no_claim"));
        assert!(row.get::<bool, _>("no_lease"));
    }
}

#[tokio::test]
async fn a_retry_stays_pending_and_is_due_after_the_delay() {
    let db = spawn_db().await;
    let store = store(&db);
    let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let claimed = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();

    assert_ok!(
        store
            .complete(
                &id,
                &claimed[0].claim_id,
                &Completion::RetryIn {
                    delay: TimeDelta::seconds(30),
                    error: "e".into(),
                },
            )
            .await
    );

    let row = sqlx::query(
        "SELECT status, last_error, completed_at IS NULL AS open, claim_id IS NULL AS no_claim, \
         locked_until IS NULL AS no_lease, \
         extract(epoch FROM (available_at - now()))::float8 AS wait \
         FROM outbox_messages WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_one(&db.pool())
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert_eq!(
        row.get::<Option<String>, _>("last_error").as_deref(),
        Some("e")
    );
    assert!(row.get::<bool, _>("open"));
    assert!(row.get::<bool, _>("no_claim"));
    assert!(row.get::<bool, _>("no_lease"));
    let wait = row.get::<f64, _>("wait");
    assert!((25.0..=30.5).contains(&wait), "wait was {wait}");
    assert!(
        store
            .claim_due(1, LEASE, &OutboxKind::ALL)
            .await
            .unwrap()
            .is_empty()
    );
}

/// A throttled message gives back the attempt its claim took, unless it is older than the
/// refund window, and is due again after the wait.
#[tokio::test]
async fn a_throttle_refunds_the_attempt_only_inside_the_refund_window() {
    let db = spawn_db().await;
    let store = store(&db);
    let young = record(&db, OutboxKind::NewsletterIssue, Uuid::new_v4()).await;
    let old = record(&db, OutboxKind::NewsletterIssue, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET created_at = now() - interval '2 hours' WHERE id = $1",
        old,
    )
    .await;
    let claimed = store.claim_due(2, LEASE, &OutboxKind::ALL).await.unwrap();
    assert_eq!(claimed.len(), 2);

    for message in &claimed {
        assert_ok!(
            store
                .complete(
                    &message.id,
                    &message.claim_id,
                    &Completion::Throttled {
                        delay: TimeDelta::seconds(60),
                        error: "throttled for 60 s".into(),
                        refund_window: TimeDelta::hours(1),
                    },
                )
                .await
        );
    }

    let attempts = |id: OutboxMessageId| {
        let db = &db;
        async move {
            let row = sqlx::query(
                "SELECT attempts, status, last_error,                  extract(epoch FROM (available_at - now()))::float8 AS wait                  FROM outbox_messages WHERE id = $1",
            )
            .bind(id.as_uuid())
            .fetch_one(&db.pool())
            .await
            .unwrap();
            assert_eq!(row.get::<String, _>("status"), "pending");
            assert_eq!(
                row.get::<Option<String>, _>("last_error").as_deref(),
                Some("throttled for 60 s")
            );
            let wait = row.get::<f64, _>("wait");
            assert!((55.0..=60.5).contains(&wait), "wait was {wait}");
            row.get::<i32, _>("attempts")
        }
    };
    assert_eq!(
        attempts(young).await,
        0,
        "the young message's attempt was not refunded"
    );
    assert_eq!(
        attempts(old).await,
        1,
        "the old message's attempt was refunded"
    );
}

/// A message whose lease ran out on its last attempt (its relay was killed mid-delivery) is
/// claimed again with one attempt past the limit, which the service ends dead without sending.
#[tokio::test]
async fn an_expired_lease_on_the_last_attempt_is_claimed_past_the_limit() {
    let db = spawn_db().await;
    let store = store(&db);
    let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET attempts = 10, claim_id = gen_random_uuid(), \
         locked_until = now() - interval '1 second' WHERE id = $1",
        id,
    )
    .await;

    let claimed = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();

    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, id);
    assert_eq!(claimed[0].attempts, 11);
}

/// Finished rows are deleted once their retention passes: Delivered and Discarded after the
/// settled retention (Issue Emails after their shorter one), Dead after the longer dead
/// retention. Pending rows are never deleted.
#[tokio::test]
async fn forget_finished_deletes_only_rows_past_their_retention() {
    let db = spawn_db().await;
    let store = store(&db);
    let finished_as = |kind: OutboxKind, status: &'static str, days: i32| {
        let db = &db;
        async move {
            let id = record(db, kind, Uuid::new_v4()).await;
            sqlx::query(
                "UPDATE outbox_messages SET status = $2, \
                 completed_at = now() - make_interval(days => $3) WHERE id = $1",
            )
            .bind(id.as_uuid())
            .bind(status)
            .bind(days)
            .execute(&db.pool())
            .await
            .expect("Failed to update.");
            id
        }
    };
    let finished = |status, days| finished_as(OutboxKind::AdminInvite, status, days);
    let _old_issue_email = finished_as(OutboxKind::NewsletterIssue, "delivered", 3).await;
    let _old_discarded_issue_email = finished_as(OutboxKind::NewsletterIssue, "discarded", 3).await;
    let new_issue_email = finished_as(OutboxKind::NewsletterIssue, "delivered", 1).await;
    let dead_issue_email = finished_as(OutboxKind::NewsletterIssue, "dead", 3).await;
    let _old_delivered = finished("delivered", 8).await;
    let new_delivered = finished("delivered", 6).await;
    let _old_discarded = finished("discarded", 8).await;
    let new_dead = finished("dead", 8).await;
    let _old_dead = finished("dead", 31).await;
    let pending = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET created_at = now() - interval '90 days', \
         available_at = now() + interval '1 day' WHERE id = $1",
        pending,
    )
    .await;

    let forgotten = store
        .forget_finished(
            TimeDelta::days(7),
            TimeDelta::hours(48),
            TimeDelta::days(30),
        )
        .await
        .unwrap();

    assert_eq!(forgotten, 5);
    let left: HashSet<Uuid> = sqlx::query_scalar("SELECT id FROM outbox_messages")
        .fetch_all(&db.pool())
        .await
        .unwrap()
        .into_iter()
        .collect();
    let expected: HashSet<Uuid> = [
        new_delivered,
        new_dead,
        pending,
        new_issue_email,
        dead_issue_email,
    ]
    .iter()
    .map(|id| id.as_uuid())
    .collect();
    assert_eq!(
        left, expected,
        "only the rows still within their retention, and pending ones, are left"
    );
}

#[tokio::test]
async fn find_newer_returns_the_newest_later_row_of_the_given_kinds() {
    let db = spawn_db().await;
    let store = store(&db);
    let subject = Uuid::new_v4();
    let first = record(&db, OutboxKind::PublisherSuspended, subject).await;
    let _other_subject = record(&db, OutboxKind::PublisherReinstated, Uuid::new_v4()).await;
    let _other_kind = record(&db, OutboxKind::AdminInvite, subject).await;
    let second = record(&db, OutboxKind::PublisherReinstated, subject).await;
    let third = record(&db, OutboxKind::PublisherRejected, subject).await;
    // Newest of all, of a matching kind, but about another subject.
    let _newest_other_subject = record(&db, OutboxKind::PublisherRejected, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET status = 'delivered' WHERE id = $1",
        third,
    )
    .await;
    let kinds = [
        OutboxKind::PublisherSuspended,
        OutboxKind::PublisherReinstated,
        OutboxKind::PublisherRejected,
    ];
    let seq_of = |id: OutboxMessageId| {
        let pool = db.pool();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT seq FROM outbox_messages WHERE id = $1")
                .bind(id.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    let after_first = store
        .find_newer(subject, &kinds, seq_of(first).await)
        .await
        .unwrap();
    assert_eq!(after_first, Some((OutboxKind::PublisherRejected, third)));

    let after_third = store
        .find_newer(subject, &kinds, seq_of(third).await)
        .await
        .unwrap();
    assert_eq!(after_third, None);

    let narrowed = store
        .find_newer(
            subject,
            &[OutboxKind::PublisherReinstated],
            seq_of(first).await,
        )
        .await
        .unwrap();
    assert_eq!(narrowed, Some((OutboxKind::PublisherReinstated, second)));
}

#[tokio::test]
async fn the_app_role_can_use_the_table() {
    let db = spawn_db().await;
    let store = store(&db);
    let id = OutboxMessageId::new();
    let mut tx = db.runtime_pool().begin().await.unwrap();
    insert_outbox_message(
        &mut tx,
        &id,
        OutboxKind::ConfirmationRequest,
        Uuid::new_v4(),
        &payload(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let claimed = store.claim_due(1, LEASE, &OutboxKind::ALL).await.unwrap();
    assert_eq!(claimed[0].id, id);
    assert_ok!(
        store
            .complete(&id, &claimed[0].claim_id, &Completion::Delivered)
            .await
    );
    assert_ok!(store.find_newer(Uuid::new_v4(), &OutboxKind::ALL, 0).await);
}

#[tokio::test]
async fn the_figures_tell_an_outage_from_a_stopped_relay() {
    let db = spawn_db().await;
    let store = store(&db);
    assert_eq!(store.stats().await.unwrap(), OutboxStats::default());

    // An outage: recorded 20 minutes ago, failed, and not due again for a while.
    let retrying = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET created_at = now() - interval '20 minutes', attempts = 7, \
         last_error = 'status 503', available_at = now() + interval '10 minutes' WHERE id = $1",
        retrying,
    )
    .await;
    let outage = store.stats().await.unwrap().transactional;
    assert_eq!((outage.pending, outage.retrying), (1, 1));
    assert_eq!(outage.oldest_due, TimeDelta::zero());
    assert!(outage.oldest_pending >= TimeDelta::minutes(20));

    // A stopped relay: due for 5 minutes, and one whose claim lapsed 2 minutes ago.
    let waiting = record(&db, OutboxKind::NewsletterIssue, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET available_at = now() - interval '5 minutes' WHERE id = $1",
        waiting,
    )
    .await;
    let lapsed = record(&db, OutboxKind::NewsletterIssue, Uuid::new_v4()).await;
    exec(
        &db,
        "UPDATE outbox_messages SET available_at = now() - interval '1 hour', attempts = 1, \
         locked_until = now() - interval '2 minutes' WHERE id = $1",
        lapsed,
    )
    .await;
    let bulk = store.stats().await.unwrap().bulk;
    assert_eq!((bulk.pending, bulk.retrying), (2, 0));
    assert!(bulk.oldest_due >= TimeDelta::minutes(5), "{bulk:?}");
    assert!(bulk.oldest_due < TimeDelta::minutes(6), "{bulk:?}");
}

#[tokio::test]
async fn the_figures_count_dead_messages_and_the_recent_ones_apart() {
    let db = spawn_db().await;
    for (status, ago) in [
        ("dead", "1 minute"),
        ("dead", "2 hours"),
        ("delivered", "1 minute"),
        ("discarded", "1 minute"),
    ] {
        let id = record(&db, OutboxKind::ConfirmationRequest, Uuid::new_v4()).await;
        sqlx::query(
            "UPDATE outbox_messages SET status = $2, completed_at = now() - $3::text::interval \
             WHERE id = $1",
        )
        .bind(id.as_uuid())
        .bind(status)
        .bind(ago)
        .execute(&db.pool())
        .await
        .unwrap();
    }

    let stats = store(&db).stats().await.unwrap();

    assert_eq!(stats.transactional.dead, 2);
    assert_eq!(stats.transactional.dead_last_hour, 1);
    assert_eq!(stats.transactional.pending, 0);
    assert_eq!(stats.bulk.dead, 0);
}
