//! The Postgres adapter for the outbox datastore port, run as the runtime role `jarida_app`.
//! Rows are arranged and read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use chrono::TimeDelta;
use claims::{assert_matches, assert_ok};
use jarida_lib::domain::outbox::dead_message_service::DeadMessageService;
use jarida_lib::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use jarida_lib::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
use jarida_lib::domain::outbox::ports::outbox_stats::OutboxStatsPort;
use jarida_lib::domain::outbox::values::encoded_payload::EncodedPayload;
use jarida_lib::domain::outbox::values::enums::Completion;
use jarida_lib::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
use jarida_lib::domain::outbox::values::outbox_kind::OutboxKind;
use jarida_lib::domain::outbox::values::outbox_stats::OutboxStats;
use jarida_lib::domain::outbox::values::redrive::{
    DeadFilter, RedriveTarget, RedriveWindows, Redriven,
};
use jarida_lib::domain::shared::ids::AccountId;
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

const WINDOWS: RedriveWindows = RedriveWindows {
    transactional: TimeDelta::hours(21),
    bulk: TimeDelta::hours(20),
};

fn dead_messages(db: &TestDb) -> DeadMessageService<OutboxDatastore> {
    DeadMessageService::new(store(db), WINDOWS)
}

/// An Active Admin, for the Audit Event of a re-drive to name.
async fn an_admin(db: &TestDb) -> AccountId {
    let id = AccountId::new();
    sqlx::query(
        "INSERT INTO accounts (id, email, role, status) VALUES ($1, $2, 'admin', 'active')",
    )
    .bind(id.as_uuid())
    .bind(format!("{}@example.com", id.as_uuid()))
    .execute(&db.pool())
    .await
    .expect("Failed to insert an admin.");
    id
}

/// A message recorded `hours` ago that ended Dead, an Issue Email of `issue` if given.
async fn dead(db: &TestDb, kind: OutboxKind, hours: i32, issue: Option<Uuid>) -> OutboxMessageId {
    let id = record(db, kind, Uuid::new_v4()).await;
    let payload = issue.map_or("{}".to_string(), |issue| {
        format!(r#"{{"issue_id": "{issue}"}}"#)
    });
    sqlx::query(
        "UPDATE outbox_messages SET status = 'dead', attempts = 10, outcome_reason = 'gone', \
         last_error = 'status 503', completed_at = now(), payload = $3::jsonb, \
         created_at = now() - make_interval(hours => $2) WHERE id = $1",
    )
    .bind(id.as_uuid())
    .bind(hours)
    .bind(payload)
    .execute(&db.pool())
    .await
    .expect("Failed to arrange a dead message.");
    id
}

fn matching(kind: Option<OutboxKind>, issue: Option<Uuid>) -> RedriveTarget {
    RedriveTarget::matching(DeadFilter::new(kind, issue).unwrap()).unwrap()
}

#[tokio::test]
async fn a_re_driven_message_is_claimed_again_under_its_id_with_fresh_attempts() {
    let db = spawn_db().await;
    let admin = an_admin(&db).await;
    let id = dead(&db, OutboxKind::AdminInvite, 1, None).await;
    let other = dead(&db, OutboxKind::AdminInvite, 1, None).await;
    let target = RedriveTarget::messages(vec![id]).unwrap();

    let outcome = dead_messages(&db)
        .redrive(admin, &target, false)
        .await
        .unwrap();

    assert_eq!(
        outcome,
        Redriven {
            redriven: 1,
            held_back: 0,
            more: false
        }
    );
    let claimed = store(&db)
        .claim_due(10, LEASE, &OutboxKind::ALL)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_ne!(claimed[0].id, other);
    assert_eq!((claimed[0].id, claimed[0].attempts), (id, 1));
    let cleared: bool = sqlx::query_scalar(
        "SELECT outcome_reason IS NULL AND completed_at IS NULL AND last_error = 'status 503' \
         FROM outbox_messages WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_one(&db.pool())
    .await
    .unwrap();
    assert!(cleared);

    // Asking again finds nothing Dead, and leaves no second event.
    let again = dead_messages(&db)
        .redrive(admin, &target, false)
        .await
        .unwrap();
    assert_eq!(again.redriven, 0);
    let events: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT actor_account_id, details ->> 'redriven', details ->> 'ids' \
         FROM audit_events WHERE action = 'outbox.redriven'",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(
        events,
        [(admin.as_uuid(), "1".into(), id.as_uuid().to_string())]
    );
}

#[tokio::test]
async fn messages_past_their_lanes_window_are_held_back_unless_duplicates_are_accepted() {
    let db = spawn_db().await;
    let admin = an_admin(&db).await;
    let service = dead_messages(&db);
    // Between the two windows: safe on the transactional lane only.
    dead(&db, OutboxKind::AdminInvite, 20, None).await;
    dead(&db, OutboxKind::AdminInvite, 22, None).await;
    let issue = Uuid::new_v4();
    dead(&db, OutboxKind::NewsletterIssue, 19, Some(issue)).await;
    dead(&db, OutboxKind::NewsletterIssue, 20, Some(issue)).await;

    for target in [
        matching(Some(OutboxKind::AdminInvite), None),
        matching(None, Some(issue)),
    ] {
        let held = service.redrive(admin, &target, false).await.unwrap();
        assert_eq!((held.redriven, held.held_back), (1, 1), "{target:?}");
        assert!(!held.more);

        let accepted = service.redrive(admin, &target, true).await.unwrap();
        assert_eq!(
            (accepted.redriven, accepted.held_back),
            (1, 0),
            "{target:?}"
        );
    }
}

#[tokio::test]
async fn a_filter_re_drives_only_dead_messages_of_its_kind_and_issue() {
    let db = spawn_db().await;
    let admin = an_admin(&db).await;
    let (mine, theirs) = (Uuid::new_v4(), Uuid::new_v4());
    let wanted = dead(&db, OutboxKind::NewsletterIssue, 1, Some(mine)).await;
    dead(&db, OutboxKind::NewsletterIssue, 1, Some(theirs)).await;
    dead(&db, OutboxKind::AdminInvite, 1, None).await;
    let delivered = dead(&db, OutboxKind::NewsletterIssue, 1, Some(mine)).await;
    exec(
        &db,
        "UPDATE outbox_messages SET status = 'delivered' WHERE id = $1",
        delivered,
    )
    .await;

    let outcome = dead_messages(&db)
        .redrive(admin, &matching(None, Some(mine)), false)
        .await
        .unwrap();

    assert_eq!((outcome.redriven, outcome.held_back), (1, 0));
    let pending: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM outbox_messages WHERE status = 'pending'")
            .fetch_all(&db.pool())
            .await
            .unwrap();
    assert_eq!(pending, [wanted.as_uuid()]);
}

#[tokio::test]
async fn a_new_message_goes_out_before_a_re_driven_backlog() {
    let db = spawn_db().await;
    let admin = an_admin(&db).await;
    for _ in 0..3 {
        dead(&db, OutboxKind::ConfirmationRequest, 1, None).await;
    }
    dead_messages(&db)
        .redrive(
            admin,
            &matching(Some(OutboxKind::ConfirmationRequest), None),
            false,
        )
        .await
        .unwrap();
    let fresh = record(&db, OutboxKind::ConfirmationRequest, Uuid::new_v4()).await;

    let claimed = store(&db)
        .claim_due(1, LEASE, &OutboxKind::ALL)
        .await
        .unwrap();

    assert_eq!(claimed[0].id, fresh);
}

#[tokio::test]
async fn dead_messages_are_listed_newest_first_a_page_at_a_time() {
    let db = spawn_db().await;
    let service = dead_messages(&db);
    let issue = Uuid::new_v4();
    let old = dead(&db, OutboxKind::AdminInvite, 30, None).await;
    let middle = dead(&db, OutboxKind::NewsletterIssue, 1, Some(issue)).await;
    let newest = dead(&db, OutboxKind::AdminInvite, 1, None).await;
    record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let all = DeadFilter::new(None, None).unwrap();

    let first = service.list_dead(&all, None, 2).await.unwrap();
    assert_eq!(
        first.iter().map(|m| m.id).collect::<Vec<_>>(),
        [newest, middle]
    );
    assert_eq!(first[1].issue_id, Some(issue));
    assert_eq!(first[0].reason.as_deref(), Some("gone"));
    assert!(first[0].duplicate_safe);

    let second = service
        .list_dead(&all, Some(first[1].seq), 2)
        .await
        .unwrap();
    assert_eq!(second.iter().map(|m| m.id).collect::<Vec<_>>(), [old]);
    assert!(!second[0].duplicate_safe);

    let of_issue = DeadFilter::new(None, Some(issue)).unwrap();
    let listed = service.list_dead(&of_issue, None, 10).await.unwrap();
    assert_eq!(listed.iter().map(|m| m.id).collect::<Vec<_>>(), [middle]);
}

#[tokio::test]
async fn a_released_message_is_due_at_once_with_its_attempt_back() {
    let db = spawn_db().await;
    let store = store(&db);
    let id = record(&db, OutboxKind::AdminInvite, Uuid::new_v4()).await;
    let claim = || store.claim_due(5, TimeDelta::seconds(120), &[OutboxKind::AdminInvite]);

    let first = claim().await.unwrap().remove(0);
    assert_eq!(first.attempts, 1);
    assert!(claim().await.unwrap().is_empty(), "the lease did not hold");
    store
        .complete(&first.id, &first.claim_id, &Completion::Released)
        .await
        .unwrap();

    let second = claim().await.unwrap().remove(0);
    assert_eq!((second.id, second.attempts), (id, 1));
    // The first claim is over, so it can no longer release what the second holds.
    assert!(matches!(
        store
            .complete(&first.id, &first.claim_id, &Completion::Released)
            .await,
        Err(CompleteError::ClaimLost)
    ));
}
