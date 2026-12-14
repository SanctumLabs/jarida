//! The Postgres adapter for the subscription datastore port, run as the runtime role
//! `jarida_app`. Rows are read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use crate::conf::test_newsletters::{TestNewsletters, confirmation_request, published_newsletter};
use claims::{assert_err, assert_matches, assert_ok};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::newsletter::Newsletter;
use jarida_lib::domain::newsletter::entities::subscriber::Subscriber;
use jarida_lib::domain::newsletter::entities::subscription::Subscription;
use jarida_lib::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use jarida_lib::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use jarida_lib::domain::newsletter::ports::subscription_datastore::{
    EndOutcome, SubscriptionDatastorePort,
};
use jarida_lib::domain::newsletter::values::confirmation_token::ConfirmationToken;
use jarida_lib::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use jarida_lib::domain::newsletter::values::newsletter_status::NewsletterStatus;
use jarida_lib::domain::newsletter::values::subscriber_name::SubscriberName;
use jarida_lib::domain::newsletter::values::subscription_status::SubscriptionStatus;
use jarida_lib::domain::shared::ids::NewsletterId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use sqlx::{Postgres, Row, Transaction};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

fn store(db: &TestDb) -> SubscriptionDatastore {
    SubscriptionDatastore::new(
        PostgresClient::new(&db.db_settings()).expect("Failed to build a client"),
    )
}

fn ursula() -> Subscriber {
    Subscriber::new(
        SubscriberName::new("le guin").unwrap(),
        EmailAddress::new("ursula@example.com").unwrap(),
    )
}

async fn count(db: &TestDb, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(&db.pool())
        .await
        .expect("Failed to count.")
}

async fn subscription_count(db: &TestDb) -> i64 {
    count(db, "SELECT count(*) FROM subscriptions").await
}

/// Stores a Pending Subscription of `subscriber` to `newsletter`, as their first Subscription to
/// it after `sent` Confirmation Requests in all.
async fn subscribe(
    store: &SubscriptionDatastore,
    subscriber: &Subscriber,
    newsletter: &Newsletter,
    sent: usize,
) -> Subscription {
    let subscription = Subscription::pending(subscriber.clone(), *newsletter.id());
    assert_ok!(
        store
            .insert_subscription(
                &subscription,
                &ConfirmationToken::generate(),
                None,
                sent,
                &requested(&subscription),
                &confirmation_request(&subscription, &ConfirmationToken::generate())
            )
            .await
    );
    subscription
}

/// The Audit Event of the Subscribe that created `subscription`.
fn requested(subscription: &Subscription) -> AuditEvent {
    AuditEvent::now(
        Actor::Subscriber(*subscription.subscriber().id()),
        AuditAction::SubscriptionRequested,
        Resource::subscription(subscription.id()),
    )
}

/// The Audit Event of a Subscribe that sent `subscription` another Confirmation Request.
fn resent(subscription: &Subscription) -> AuditEvent {
    requested(subscription).with_detail("resend", "true")
}

/// The Audit Event of the Confirm of `subscription`.
fn confirmed(subscription: &Subscription) -> AuditEvent {
    AuditEvent::now(
        Actor::Subscriber(*subscription.subscriber().id()),
        AuditAction::SubscriptionConfirmed,
        Resource::subscription(subscription.id()),
    )
}

/// The Audit Events of `action`, oldest first: (actor kind, actor subscriber, resource type,
/// resource id, details).
async fn events_of(
    db: &TestDb,
    action: &str,
) -> Vec<(String, Option<Uuid>, String, String, String)> {
    sqlx::query(
        "SELECT actor_kind, actor_subscriber_id, resource_type, resource_id, details::text AS details \
         FROM audit_events WHERE action = $1 ORDER BY occurred_at, id",
    )
    .bind(action)
    .fetch_all(&db.pool())
    .await
    .unwrap()
    .iter()
    .map(|row| {
        (
            row.get("actor_kind"),
            row.get("actor_subscriber_id"),
            row.get("resource_type"),
            row.get("resource_id"),
            row.get("details"),
        )
    })
    .collect()
}

/// A Subscribe stores the Subscription with its Audit Event, naming the Subscriber as the actor,
/// and the Change Records of the Subscriber and the Subscription carry the same actor.
#[tokio::test]
async fn a_subscribe_writes_subscription_requested_by_the_subscriber() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;

    let subscription = subscribe(&store, &ursula(), &newsletter, 0).await;

    let subscriber_id = *subscription.subscriber().id();
    assert_eq!(
        events_of(&db, "subscription.requested").await,
        vec![(
            "subscriber".to_string(),
            Some(subscriber_id.as_uuid()),
            "subscription".to_string(),
            subscription.id().as_uuid().to_string(),
            "{}".to_string(),
        )]
    );
    let actors: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT DISTINCT app_actor FROM change_records \
         WHERE table_name IN ('subscribers', 'subscriptions')",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(
        actors,
        vec![Some(format!("subscriber:{}", subscriber_id.as_uuid()))]
    );
}

#[tokio::test]
async fn a_resend_is_requested_with_resend_true() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;

    subscription.request_confirmation_again();
    assert_ok!(
        store
            .renew_confirmation_request(
                &subscription,
                &ConfirmationToken::generate(),
                1,
                &resent(&subscription),
                &confirmation_request(&subscription, &ConfirmationToken::generate())
            )
            .await
    );

    let events = events_of(&db, "subscription.requested").await;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].4, "{}");
    assert_eq!(events[1].0, "subscriber");
    assert_eq!(events[1].3, subscription.id().as_uuid().to_string());
    assert_eq!(events[1].4, r#"{"resend": "true"}"#);
}

#[tokio::test]
async fn a_confirm_writes_subscription_confirmed() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;
    subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();

    assert_ok!(
        store
            .update_subscription_status(&subscription, &confirmed(&subscription))
            .await
    );

    assert_eq!(status_of(&db, &subscription).await, "confirmed");
    // Confirm records when, for an Issue's Audience.
    let confirmed_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT confirmed_at FROM subscriptions WHERE id = $1")
            .bind(subscription.id().as_uuid())
            .fetch_one(&db.pool())
            .await
            .expect("Failed to fetch confirmed_at.");
    assert!(confirmed_at.is_some());
    assert_eq!(
        events_of(&db, "subscription.confirmed").await,
        vec![(
            "subscriber".to_string(),
            Some(subscription.subscriber().id().as_uuid()),
            "subscription".to_string(),
            subscription.id().as_uuid().to_string(),
            "{}".to_string(),
        )]
    );
}

/// Personal data stays out of Change Records: a Subscriber's row is recorded without its name and
/// email address.
#[tokio::test]
async fn subscriber_change_records_exclude_name_and_email() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let subscription = subscribe(&store, &ursula(), &newsletter, 0).await;

    let records: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT new_row FROM change_records WHERE table_name = 'subscribers'")
            .fetch_all(&db.pool())
            .await
            .unwrap();

    assert_eq!(records.len(), 1);
    let row = records[0].as_object().unwrap();
    assert_eq!(
        row["id"],
        subscription.subscriber().id().as_uuid().to_string()
    );
    assert!(!row.contains_key("name"), "{row:?}");
    assert!(!row.contains_key("email"), "{row:?}");
    let stored = serde_json::to_string(&records).unwrap();
    assert!(!stored.contains("ursula@example.com") && !stored.contains("le guin"));
}

#[tokio::test]
async fn subscribe_and_confirm_leave_no_unmatched_changes() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;
    subscription.request_confirmation_again();
    assert_ok!(
        store
            .renew_confirmation_request(
                &subscription,
                &ConfirmationToken::generate(),
                1,
                &resent(&subscription),
                &confirmation_request(&subscription, &ConfirmationToken::generate())
            )
            .await
    );
    subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    assert_ok!(
        store
            .update_subscription_status(&subscription, &confirmed(&subscription))
            .await
    );

    // Subscriber insert, Subscription insert, Subscription update by Confirm.
    assert!(count(&db, "SELECT count(*) FROM change_records WHERE table_name IN ('subscribers', 'subscriptions')").await >= 3);
    assert_no_unmatched_changes(&db).await;
}

async fn status_of(db: &TestDb, subscription: &Subscription) -> String {
    sqlx::query_scalar("SELECT status FROM subscriptions WHERE id = $1")
        .bind(subscription.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .expect("Failed to fetch the subscription status.")
}

async fn assert_no_unmatched_changes(db: &TestDb) {
    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&db.pool())
        .await
        .unwrap();
    assert!(
        unmatched.is_empty(),
        "{} unmatched change records",
        unmatched.len()
    );
}

/// Two Subscribes after the Subscriber's Subscription Expired. Both read the Expired one as the
/// latest; the loser reads the Confirmation Request count only after the winner committed, so its
/// count matches. Its insert must still be refused, because the latest Subscription it saw is no
/// longer the latest.
#[tokio::test]
async fn an_insert_that_saw_a_stale_latest_subscription_is_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = TestNewsletters::new(&db)
        .await
        .published("Weekly Rust")
        .await;
    let expired = subscribe(&store, &ursula(), &newsletter, 0).await;
    let winner = Subscription::pending(expired.subscriber().clone(), *newsletter.id());
    assert_ok!(
        store
            .insert_subscription(
                &winner,
                &ConfirmationToken::generate(),
                Some(expired.id()),
                1,
                &requested(&winner),
                &confirmation_request(&winner, &ConfirmationToken::generate())
            )
            .await
    );

    let loser = Subscription::pending(expired.subscriber().clone(), *newsletter.id());
    let stale = store
        .insert_subscription(
            &loser,
            &ConfirmationToken::generate(),
            Some(expired.id()),
            2,
            &requested(&loser),
            &confirmation_request(&loser, &ConfirmationToken::generate()),
        )
        .await;

    assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));
    assert_eq!(subscription_count(&db).await, 2);
}

/// The guard does not refuse an insert whose reads were consistent.
#[tokio::test]
async fn an_insert_that_saw_the_current_latest_subscription_is_stored() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = TestNewsletters::new(&db)
        .await
        .published("Weekly Rust")
        .await;
    let expired = subscribe(&store, &ursula(), &newsletter, 0).await;

    let next = Subscription::pending(expired.subscriber().clone(), *newsletter.id());
    assert_ok!(
        store
            .insert_subscription(
                &next,
                &ConfirmationToken::generate(),
                Some(expired.id()),
                1,
                &requested(&next),
                &confirmation_request(&next, &ConfirmationToken::generate())
            )
            .await
    );

    assert_eq!(subscription_count(&db).await, 2);
}

/// The guard's "latest Subscription" is the latest to the Subscription's Newsletter: one to
/// another Newsletter is not it, while the Confirmation Request count spans both.
#[tokio::test]
async fn the_expected_latest_subscription_is_per_newsletter() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let rust = newsletters.published("Weekly Rust").await;
    let haskell = newsletters.published("Haskell Digest").await;
    let to_rust = subscribe(&store, &ursula(), &rust, 0).await;

    // To Haskell, having read Rust's Subscription as the latest: refused.
    let to_haskell = Subscription::pending(to_rust.subscriber().clone(), *haskell.id());
    let stale = store
        .insert_subscription(
            &to_haskell,
            &ConfirmationToken::generate(),
            Some(to_rust.id()),
            1,
            &requested(&to_haskell),
            &confirmation_request(&to_haskell, &ConfirmationToken::generate()),
        )
        .await;
    assert_matches!(stale, Err(SubscribeError::ChangedConcurrently { .. }));

    // Having read none to Haskell, and one Confirmation Request sent in all: stored.
    assert_ok!(
        store
            .insert_subscription(
                &to_haskell,
                &ConfirmationToken::generate(),
                None,
                1,
                &requested(&to_haskell),
                &confirmation_request(&to_haskell, &ConfirmationToken::generate())
            )
            .await
    );
    assert_eq!(subscription_count(&db).await, 2);
}

#[tokio::test]
async fn the_confirmed_index_is_per_newsletter() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let rust = newsletters.published("Weekly Rust").await;
    let haskell = newsletters.published("Haskell Digest").await;
    let subscriber = ursula();
    let to_rust = subscribe(&store, &subscriber, &rust, 0).await;
    let to_haskell = subscribe(&store, &subscriber, &haskell, 1).await;
    let rust_again = Subscription::pending(subscriber.clone(), *rust.id());
    assert_ok!(
        store
            .insert_subscription(
                &rust_again,
                &ConfirmationToken::generate(),
                Some(to_rust.id()),
                2,
                &requested(&rust_again),
                &confirmation_request(&rust_again, &ConfirmationToken::generate())
            )
            .await
    );
    let runtime = db.runtime_pool();
    let confirm = |subscription: &Subscription| {
        sqlx::query(
            "UPDATE subscriptions SET status = 'confirmed', confirmed_at = now() WHERE id = $1",
        )
        .bind(subscription.id().as_uuid())
        .execute(&runtime)
    };

    // One Confirmed Subscription to each Newsletter is allowed.
    assert_ok!(confirm(&to_rust).await);
    assert_ok!(confirm(&to_haskell).await);
    // A second to the same Newsletter is not.
    let err = assert_err!(confirm(&rust_again).await);
    assert!(
        err.to_string()
            .contains("subscriptions_one_confirmed_per_subscriber_idx"),
        "{err}"
    );
}

/// Review Focus: once a Delete has committed, no Pending Subscription to that Newsletter is
/// stored, whether new or a resend, even by a Subscribe that read it as Published.
#[tokio::test]
async fn a_subscribe_after_a_committed_delete_is_unavailable() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;
    let mut pending = subscribe(&store, &ursula(), &newsletter, 0).await;

    newsletters.delete(&mut newsletter).await;

    let octavia = Subscriber::new(
        SubscriberName::new("Octavia").unwrap(),
        EmailAddress::new("octavia@example.com").unwrap(),
    );
    let new = Subscription::pending(octavia, *newsletter.id());
    assert_matches!(
        store
            .insert_subscription(
                &new,
                &ConfirmationToken::generate(),
                None,
                0,
                &requested(&new),
                &confirmation_request(&new, &ConfirmationToken::generate())
            )
            .await,
        Err(SubscribeError::NewsletterUnavailable)
    );
    pending.request_confirmation_again();
    assert_matches!(
        store
            .renew_confirmation_request(
                &pending,
                &ConfirmationToken::generate(),
                1,
                &resent(&pending),
                &confirmation_request(&pending, &ConfirmationToken::generate())
            )
            .await,
        Err(SubscribeError::NewsletterUnavailable)
    );

    assert_eq!(subscription_count(&db).await, 1);
    assert_eq!(count(&db, "SELECT count(*) FROM subscribers").await, 1);
    assert_eq!(
        count(&db, "SELECT count(*) FROM subscription_tokens").await,
        1
    );
}

#[tokio::test]
async fn subscribing_to_a_draft_or_unknown_newsletter_is_unavailable() {
    let db = spawn_db().await;
    let store = store(&db);
    let draft = TestNewsletters::new(&db).await.draft("Weekly Rust").await;

    for newsletter_id in [*draft.id(), NewsletterId::new()] {
        let subscription = Subscription::pending(ursula(), newsletter_id);
        assert_matches!(
            store
                .insert_subscription(
                    &subscription,
                    &ConfirmationToken::generate(),
                    None,
                    0,
                    &requested(&subscription),
                    &confirmation_request(&subscription, &ConfirmationToken::generate())
                )
                .await,
            Err(SubscribeError::NewsletterUnavailable)
        );
    }
    assert_eq!(subscription_count(&db).await, 0);
}

/// How long a test waits for a backend to block on a row lock before failing.
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Waits until some backend is waiting on a lock while running a query containing `fragment`,
/// polling `pg_stat_activity` as the owner. Fails after [LOCK_WAIT_TIMEOUT], or if `task` finished
/// first: it was never blocked.
async fn wait_until_blocked<T>(db: &TestDb, fragment: &str, task: &tokio::task::JoinHandle<T>) {
    let deadline = Instant::now() + LOCK_WAIT_TIMEOUT;
    loop {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE '%' || $1 || '%'",
        )
        .bind(fragment)
        .fetch_one(&db.pool())
        .await
        .expect("Failed to read pg_stat_activity.");
        if blocked > 0 {
            return;
        }
        assert!(
            !task.is_finished(),
            "the task finished without waiting on a lock in `{fragment}`"
        );
        assert!(
            Instant::now() < deadline,
            "no backend waited on a lock in `{fragment}` within {LOCK_WAIT_TIMEOUT:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Starts deleting `newsletter` on the owner pool the way the newsletter datastore does (its row
/// locked `FOR NO KEY UPDATE`, then updated, with its Audit Event first) and leaves the
/// transaction open.
async fn begin_delete(db: &TestDb, newsletter: &Newsletter) -> Transaction<'static, Postgres> {
    let by = newsletter.created_by().as_uuid();
    let id = newsletter.id().as_uuid();
    let mut tx = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT set_config('jarida.actor', 'account:' || $1::text, true)")
        .bind(by)
        .execute(&mut *tx)
        .await
        .expect("Failed to tag the transaction with its actor.");
    sqlx::query(
        "INSERT INTO audit_events \
            (id, occurred_at, actor_kind, actor_account_id, action, resource_type, resource_id) \
         VALUES ($1, now(), 'account', $2, 'newsletter.deleted', 'newsletter', $3::text)",
    )
    .bind(Uuid::new_v4())
    .bind(by)
    .bind(id)
    .execute(&mut *tx)
    .await
    .expect("Failed to record the audit event.");
    sqlx::query("SELECT id FROM newsletters WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("Failed to lock the newsletter.");
    sqlx::query(
        "UPDATE newsletters \
         SET status = 'deleted', status_before_delete = status, deleted_at = now(), \
         deleted_by = $2, updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(by)
    .execute(&mut *tx)
    .await
    .expect("Failed to delete the newsletter.");
    tx
}

/// The adapter's lock on the Newsletter row: the query a blocked write waits in. It leaves out the
/// lock strength, so a weaker lock fails these tests by not waiting, not by not matching.
const SHARE_LOCK_QUERY: &str = "FROM newsletters WHERE id = $1 FOR";

/// A Subscribe write waits for an uncommitted Delete of its Newsletter, then sees it Deleted. A
/// weaker lock (`FOR KEY SHARE`, or none) would not wait and would store a Pending Subscription.
#[tokio::test]
async fn a_subscribe_waits_for_an_in_flight_delete_and_is_then_unavailable() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let deleting = begin_delete(&db, &newsletter).await;

    let subscription = Subscription::pending(ursula(), *newsletter.id());
    let subscribing = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .insert_subscription(
                    &subscription,
                    &ConfirmationToken::generate(),
                    None,
                    0,
                    &requested(&subscription),
                    &confirmation_request(&subscription, &ConfirmationToken::generate()),
                )
                .await
        }
    });
    wait_until_blocked(&db, SHARE_LOCK_QUERY, &subscribing).await;

    deleting
        .commit()
        .await
        .expect("Failed to commit the delete.");

    assert_matches!(
        subscribing.await.expect("the subscribe task panicked"),
        Err(SubscribeError::NewsletterUnavailable)
    );
    assert_eq!(subscription_count(&db).await, 0);
    assert_no_unmatched_changes(&db).await;
}

/// A Confirm write waits for an uncommitted Delete of its Newsletter, then is refused and leaves
/// the Subscription Pending.
#[tokio::test]
async fn a_confirm_waits_for_an_in_flight_delete_and_is_then_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;
    let deleting = begin_delete(&db, &newsletter).await;

    subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    let confirming = tokio::spawn({
        let store = store.clone();
        let subscription = subscription.clone();
        async move {
            store
                .update_subscription_status(&subscription, &confirmed(&subscription))
                .await
        }
    });
    wait_until_blocked(&db, SHARE_LOCK_QUERY, &confirming).await;

    deleting
        .commit()
        .await
        .expect("Failed to commit the delete.");

    assert_matches!(
        confirming.await.expect("the confirm task panicked"),
        Err(ConfirmError::NewsletterDeleted)
    );
    assert_eq!(status_of(&db, &subscription).await, "pending");
    assert_no_unmatched_changes(&db).await;
}

/// A Subscribe write holds the Newsletter's row `FOR SHARE` until it commits, and a Delete
/// takes it `FOR NO KEY UPDATE`, so the Delete waits. The share lock is taken by hand here: this
/// pins the Delete's side, and the two tests above pin the adapter's.
#[tokio::test]
async fn a_delete_waits_for_an_in_flight_subscribe() {
    let db = spawn_db().await;
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;

    // Stand in for a Subscribe write that has locked the Newsletter and is about to write.
    let mut subscribe = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM newsletters WHERE id = $1 FOR SHARE")
        .bind(newsletter.id().as_uuid())
        .execute(&mut *subscribe)
        .await
        .expect("Failed to lock the newsletter.");

    let deleting = tokio::spawn({
        let newsletters = newsletters.clone();
        async move { newsletters.delete(&mut newsletter).await }
    });
    wait_until_blocked(&db, "FOR NO KEY UPDATE", &deleting).await;
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM newsletters WHERE status = 'published'"
        )
        .await,
        1
    );

    subscribe
        .commit()
        .await
        .expect("Failed to release the lock.");

    deleting.await.expect("the delete task panicked");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM newsletters WHERE status = 'deleted'"
        )
        .await,
        1
    );
    assert_no_unmatched_changes(&db).await;
}

/// Two Confirms that both read the Subscription Pending run one after the other and record one
/// `subscription.confirmed` event. The Subscriber's row is held by hand so both calls are known to
/// be past their reads and waiting on it before either writes; without the re-read under lock the
/// second would write too.
#[tokio::test]
async fn two_concurrent_confirms_record_one_event() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;
    subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();

    let mut holder = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM subscribers WHERE id = $1 FOR UPDATE")
        .bind(subscription.subscriber().id().as_uuid())
        .execute(&mut *holder)
        .await
        .expect("Failed to lock the subscriber.");

    let confirms: Vec<_> = (0..2)
        .map(|_| {
            tokio::spawn({
                let store = store.clone();
                let subscription = subscription.clone();
                async move {
                    store
                        .update_subscription_status(&subscription, &confirmed(&subscription))
                        .await
                }
            })
        })
        .collect();
    let deadline = Instant::now() + LOCK_WAIT_TIMEOUT;
    loop {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE '%FROM subscribers WHERE id = $1 FOR UPDATE%' \
               AND pid <> pg_backend_pid()",
        )
        .fetch_one(&db.pool())
        .await
        .expect("Failed to read pg_stat_activity.");
        if blocked >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "both confirms should wait on the subscriber, {blocked} did"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    holder.commit().await.expect("Failed to release the lock.");
    for confirm in confirms {
        assert_ok!(confirm.await.expect("the confirm task panicked"));
    }

    assert_eq!(status_of(&db, &subscription).await, "confirmed");
    assert_eq!(events_of(&db, "subscription.confirmed").await.len(), 1);
    assert_no_unmatched_changes(&db).await;
}

/// The shared helper stores its Owner and Newsletter with their Audit Events.
#[tokio::test]
async fn the_shared_published_newsletter_helper_leaves_no_unmatched_changes() {
    let db = spawn_db().await;

    published_newsletter(&db, "Weekly Rust").await;

    assert!(count(&db, "SELECT count(*) FROM change_records").await > 0);
    assert_no_unmatched_changes(&db).await;
}

#[tokio::test]
async fn an_existing_subscriber_keeps_their_name() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let rust = newsletters.published("Weekly Rust").await;
    let haskell = newsletters.published("Haskell Digest").await;
    let first = subscribe(&store, &ursula(), &rust, 0).await;

    // The same Subscriber, giving another name.
    let renamed = Subscriber::restore(
        *first.subscriber().id(),
        SubscriberName::new("Ursula K. Le Guin").unwrap(),
        first.subscriber().email().clone(),
    );
    subscribe(&store, &renamed, &haskell, 1).await;

    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM subscribers")
        .fetch_all(&db.pool())
        .await
        .unwrap();
    assert_eq!(names, vec!["le guin".to_string()]);
}

/// Confirm is refused for a Deleted Newsletter and the Subscription stays Pending; once the
/// Newsletter is Restored, it can be Confirmed.
#[tokio::test]
async fn confirming_for_a_deleted_newsletter_is_refused_and_stays_pending() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;
    let mut subscription = subscribe(&store, &ursula(), &newsletter, 0).await;
    newsletters.delete(&mut newsletter).await;
    assert_eq!(newsletter.status(), NewsletterStatus::Deleted);

    subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    assert_matches!(
        store
            .update_subscription_status(&subscription, &confirmed(&subscription))
            .await,
        Err(ConfirmError::NewsletterDeleted)
    );

    assert_eq!(status_of(&db, &subscription).await, "pending");
    assert_no_unmatched_changes(&db).await;
}

/// The token's Subscription carries its Newsletter, and the Newsletter's name is what the
/// Confirmation Request will say.
#[tokio::test]
async fn subscriptions_and_newsletters_are_found_with_their_newsletter() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = TestNewsletters::new(&db)
        .await
        .published("Weekly Rust")
        .await;
    let subscription = Subscription::pending(ursula(), *newsletter.id());
    let token = ConfirmationToken::generate();
    assert_ok!(
        store
            .insert_subscription(
                &subscription,
                &token,
                None,
                0,
                &requested(&subscription),
                &confirmation_request(&subscription, &token)
            )
            .await
    );

    let found = store
        .find_subscription_by_token(&token)
        .await
        .unwrap()
        .expect("the token's subscription");
    assert_eq!(found.newsletter_id(), newsletter.id());
    let latest = store
        .find_latest_subscription(subscription.subscriber(), newsletter.id())
        .await
        .unwrap()
        .expect("the latest subscription");
    assert_eq!(latest.id(), subscription.id());
    let summary = store
        .find_newsletter(newsletter.id())
        .await
        .unwrap()
        .expect("the newsletter");
    assert_eq!(summary.name.as_ref(), "Weekly Rust");
    assert_eq!(summary.status, NewsletterStatus::Published);
}

/// The Audit Event of the Unsubscribe of `subscription`.
fn unsubscribed(subscription: &Subscription) -> AuditEvent {
    AuditEvent::now(
        Actor::Subscriber(*subscription.subscriber().id()),
        AuditAction::SubscriptionUnsubscribed,
        Resource::subscription(subscription.id()),
    )
}

/// The Audit Event of the Removal of `subscription` by the Account that owns `newsletter`.
fn removed(subscription: &Subscription, newsletter: &Newsletter) -> AuditEvent {
    AuditEvent::now(
        Actor::Account(*newsletter.created_by()),
        AuditAction::SubscriptionRemoved,
        Resource::subscription(subscription.id()),
    )
}

/// `subscription` as it ends now with `status`.
fn ended(subscription: &Subscription, status: SubscriptionStatus) -> Subscription {
    let mut ended = subscription.clone();
    ended.end(status, chrono::Utc::now()).unwrap();
    ended
}

/// The stored `ended_at` of `subscription`.
async fn ended_at_of(
    db: &TestDb,
    subscription: &Subscription,
) -> Option<chrono::DateTime<chrono::Utc>> {
    sqlx::query_scalar("SELECT ended_at FROM subscriptions WHERE id = $1")
        .bind(subscription.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .expect("Failed to fetch ended_at.")
}

/// Ending writes the status and `ended_at` as the entity holds them, with exactly one Audit Event,
/// whatever Newsletter status or Subscription status it ends from; reads return the real
/// `ended_at`.
#[tokio::test]
async fn ending_writes_status_and_ended_at_with_one_event() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let unsubscribing = ended(&pending, SubscriptionStatus::Unsubscribed);

    assert_matches!(
        store
            .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
            .await,
        Ok(EndOutcome::Ended)
    );

    assert_eq!(status_of(&db, &pending).await, "unsubscribed");
    let stored_at = ended_at_of(&db, &pending).await.expect("ended_at is set");
    assert_eq!(
        stored_at.timestamp_micros(),
        unsubscribing.ended_at().unwrap().timestamp_micros()
    );
    assert_eq!(
        events_of(&db, "subscription.unsubscribed").await,
        vec![(
            "subscriber".to_string(),
            Some(pending.subscriber().id().as_uuid()),
            "subscription".to_string(),
            pending.id().as_uuid().to_string(),
            "{}".to_string(),
        )]
    );
    let found = store
        .find_subscription(pending.id())
        .await
        .unwrap()
        .expect("the subscription");
    assert_eq!(found.status(), SubscriptionStatus::Unsubscribed);
    assert_eq!(found.ended_at(), Some(&stored_at));

    // A Removal of a Confirmed Subscription of a Deleted Newsletter, with its reason.
    let newsletters = TestNewsletters::new(&db).await;
    let mut other = newsletters.published("Haskell Digest").await;
    let other_pending = subscribe(&store, pending.subscriber(), &other, 1).await;
    let mut confirmed_subscription = other_pending.clone();
    confirmed_subscription
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    assert_ok!(
        store
            .update_subscription_status(
                &confirmed_subscription,
                &confirmed(&confirmed_subscription)
            )
            .await
    );
    newsletters.delete(&mut other).await;
    let removing = ended(&confirmed_subscription, SubscriptionStatus::Removed);
    assert_matches!(
        store
            .end_subscription(
                &removing,
                &removed(&removing, &other).with_detail("reason", "spam")
            )
            .await,
        Ok(EndOutcome::Ended)
    );
    assert_eq!(status_of(&db, &removing).await, "removed");
    assert!(ended_at_of(&db, &removing).await.is_some());
    let events = events_of(&db, "subscription.removed").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "account");
    assert_eq!(events[0].4, r#"{"reason": "spam"}"#);

    assert_no_unmatched_changes(&db).await;
}

/// Ending an ended Subscription stores nothing, its Audit Event included, and reports the stored
/// status and time.
#[tokio::test]
async fn ending_an_ended_subscription_writes_nothing() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let unsubscribing = ended(&pending, SubscriptionStatus::Unsubscribed);
    assert_matches!(
        store
            .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
            .await,
        Ok(EndOutcome::Ended)
    );
    let stored_at = ended_at_of(&db, &pending).await.unwrap();
    let events_before = count(&db, "SELECT count(*) FROM audit_events").await;
    let changes_before = count(&db, "SELECT count(*) FROM change_records").await;

    // A second ending that read the Subscription before the first committed.
    let removing = ended(&pending, SubscriptionStatus::Removed);
    let outcome = store
        .end_subscription(&removing, &removed(&removing, &newsletter))
        .await
        .unwrap();

    assert_eq!(
        outcome,
        EndOutcome::AlreadyEnded(SubscriptionStatus::Unsubscribed, stored_at)
    );
    assert_eq!(status_of(&db, &pending).await, "unsubscribed");
    assert_eq!(ended_at_of(&db, &pending).await, Some(stored_at));
    assert_eq!(
        count(&db, "SELECT count(*) FROM audit_events").await,
        events_before
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM change_records").await,
        changes_before
    );
    assert_eq!(events_of(&db, "subscription.removed").await.len(), 0);
    assert_no_unmatched_changes(&db).await;
}

/// A Confirm of an ended Subscription is refused as Ended, not answered as success, and writes
/// nothing.
#[tokio::test]
async fn confirming_an_unsubscribed_subscription_is_ended() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let unsubscribing = ended(&pending, SubscriptionStatus::Unsubscribed);
    assert_matches!(
        store
            .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
            .await,
        Ok(EndOutcome::Ended)
    );

    // A Confirm that read the Subscription Pending before the ending committed.
    let mut confirming = pending.clone();
    confirming
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    assert_matches!(
        store
            .update_subscription_status(&confirming, &confirmed(&confirming))
            .await,
        Err(ConfirmError::Ended)
    );

    assert_eq!(status_of(&db, &pending).await, "unsubscribed");
    assert_eq!(events_of(&db, "subscription.confirmed").await.len(), 0);
    assert_no_unmatched_changes(&db).await;
}

/// Stands in for a Confirm in flight: its transaction has taken the Subscriber's row and the
/// Subscription's, and written Confirmed, but not committed.
async fn begin_confirm(db: &TestDb, subscription: &Subscription) -> Transaction<'static, Postgres> {
    let subscriber = subscription.subscriber().id().as_uuid();
    let mut tx = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT set_config('jarida.actor', 'subscriber:' || $1::text, true)")
        .bind(subscriber)
        .execute(&mut *tx)
        .await
        .expect("Failed to tag the transaction with its actor.");
    sqlx::query("SELECT id FROM subscribers WHERE id = $1 FOR UPDATE")
        .bind(subscriber)
        .execute(&mut *tx)
        .await
        .expect("Failed to lock the subscriber.");
    sqlx::query("SELECT id FROM subscriptions WHERE id = $1 FOR UPDATE")
        .bind(subscription.id().as_uuid())
        .execute(&mut *tx)
        .await
        .expect("Failed to lock the subscription.");
    sqlx::query(
        "UPDATE subscriptions SET status = 'confirmed', confirmed_at = now(), updated_at = now() WHERE id = $1",
    )
        .bind(subscription.id().as_uuid())
        .execute(&mut *tx)
        .await
        .expect("Failed to confirm the subscription.");
    sqlx::query(
        "INSERT INTO audit_events \
            (id, occurred_at, actor_kind, actor_subscriber_id, action, resource_type, resource_id) \
         VALUES ($1, now(), 'subscriber', $2, 'subscription.confirmed', 'subscription', $3::text)",
    )
    .bind(Uuid::new_v4())
    .bind(subscriber)
    .bind(subscription.id().as_uuid())
    .execute(&mut *tx)
    .await
    .expect("Failed to record the audit event.");
    tx
}

/// An Unsubscribe that read the Subscription Pending waits for a Confirm in flight, then ends the
/// Confirmed Subscription: the ending wins and records its event.
#[tokio::test]
async fn an_unsubscribe_waits_for_an_in_flight_confirm_then_wins() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let confirming = begin_confirm(&db, &pending).await;

    let unsubscribing = ended(&pending, SubscriptionStatus::Unsubscribed);
    let ending = tokio::spawn({
        let store = store.clone();
        let unsubscribing = unsubscribing.clone();
        async move {
            store
                .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
                .await
        }
    });
    wait_until_blocked(&db, "FROM subscribers WHERE id = $1 FOR UPDATE", &ending).await;
    assert_eq!(status_of(&db, &pending).await, "pending");

    confirming
        .commit()
        .await
        .expect("Failed to commit the confirm.");

    assert_matches!(
        ending.await.expect("the ending task panicked"),
        Ok(EndOutcome::Ended)
    );
    assert_eq!(status_of(&db, &pending).await, "unsubscribed");
    assert!(ended_at_of(&db, &pending).await.is_some());
    assert_eq!(events_of(&db, "subscription.confirmed").await.len(), 1);
    assert_eq!(events_of(&db, "subscription.unsubscribed").await.len(), 1);
    assert_no_unmatched_changes(&db).await;
}

/// An Unsubscribe and a Removal that both read the Subscription live run one after the other: one
/// ends it and records its event, the other reports the stored ending and records nothing.
#[tokio::test]
async fn two_concurrent_endings_record_one_event() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;

    let mut holder = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM subscribers WHERE id = $1 FOR UPDATE")
        .bind(pending.subscriber().id().as_uuid())
        .execute(&mut *holder)
        .await
        .expect("Failed to lock the subscriber.");

    let unsubscribing = ended(&pending, SubscriptionStatus::Unsubscribed);
    let removing = ended(&pending, SubscriptionStatus::Removed);
    let unsubscribe = tokio::spawn({
        let store = store.clone();
        let unsubscribing = unsubscribing.clone();
        async move {
            store
                .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
                .await
        }
    });
    let remove = tokio::spawn({
        let store = store.clone();
        let removing = removing.clone();
        let newsletter = newsletter.clone();
        async move {
            store
                .end_subscription(&removing, &removed(&removing, &newsletter))
                .await
        }
    });
    let deadline = Instant::now() + LOCK_WAIT_TIMEOUT;
    loop {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE '%FROM subscribers WHERE id = $1 FOR UPDATE%' \
               AND pid <> pg_backend_pid()",
        )
        .fetch_one(&db.pool())
        .await
        .expect("Failed to read pg_stat_activity.");
        if blocked >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "both endings should wait on the subscriber, {blocked} did"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    holder.commit().await.expect("Failed to release the lock.");
    let outcomes = [
        unsubscribe
            .await
            .expect("the unsubscribe task panicked")
            .unwrap(),
        remove.await.expect("the removal task panicked").unwrap(),
    ];

    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, EndOutcome::Ended))
            .count(),
        1,
        "{outcomes:?}"
    );
    let stored = status_of(&db, &pending).await;
    let stored_at = ended_at_of(&db, &pending).await.unwrap();
    let loser = outcomes
        .iter()
        .find_map(|o| match o {
            EndOutcome::AlreadyEnded(status, at) => Some((*status, *at)),
            EndOutcome::Ended => None,
        })
        .expect("one ending lost");
    assert_eq!((loser.0.as_str(), loser.1), (stored.as_str(), stored_at));
    let recorded = events_of(&db, "subscription.unsubscribed").await.len()
        + events_of(&db, "subscription.removed").await.len();
    assert_eq!(recorded, 1);
    assert_no_unmatched_changes(&db).await;
}

/// The table itself refuses an ending status without `ended_at`, `ended_at` without an ending
/// status, and a status that is not one of the five.
#[tokio::test]
async fn the_database_refuses_an_ended_status_without_ended_at() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let update = |status: &'static str, ended_at: &'static str| {
        let sql = format!(
            "UPDATE subscriptions SET status = '{status}', ended_at = {ended_at} WHERE id = $1"
        );
        let id = pending.id().as_uuid();
        let pool = db.pool();
        async move {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(id)
                .execute(&pool)
                .await
        }
    };

    assert_err!(update("unsubscribed", "NULL").await);
    assert_err!(update("closed", "NULL").await);
    assert_err!(update("confirmed", "now()").await);
    assert_err!(update("pending", "now()").await);
    assert_err!(update("expired", "NULL").await);
    assert_eq!(status_of(&db, &pending).await, "pending");

    // The owner writes outside the app, so the successful update names its actor like a
    // migration does, and leaves no unmatched change.
    let mut tx = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT set_config('jarida.actor', 'migration:test-ended-status', true)")
        .execute(&mut *tx)
        .await
        .expect("Failed to tag the transaction with its actor.");
    sqlx::query("UPDATE subscriptions SET status = 'removed', ended_at = now() WHERE id = $1")
        .bind(pending.id().as_uuid())
        .execute(&mut *tx)
        .await
        .expect("Failed to end the subscription.");
    tx.commit().await.expect("Failed to commit.");
    assert_eq!(status_of(&db, &pending).await, "removed");
    assert_no_unmatched_changes(&db).await;
}

/// The table itself refuses a Confirmed Subscription without `confirmed_at` and a Pending one with
/// it. An Ended Subscription keeps whatever it had.
#[tokio::test]
async fn the_database_refuses_a_confirmed_status_without_confirmed_at() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let update = |sql: &'static str| {
        let id = pending.id().as_uuid();
        let pool = db.pool();
        async move { sqlx::query(sql).bind(id).execute(&pool).await }
    };

    assert_err!(update("UPDATE subscriptions SET status = 'confirmed' WHERE id = $1").await);
    assert_err!(update("UPDATE subscriptions SET confirmed_at = now() WHERE id = $1").await);
    assert_eq!(status_of(&db, &pending).await, "pending");
}

/// The latest Subscription by email is the newest by Subscribed At whatever its status, and only
/// of the asked Newsletter.
#[tokio::test]
async fn latest_by_email_picks_the_newest_subscription() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let rust = newsletters.published("Weekly Rust").await;
    let haskell = newsletters.published("Haskell Digest").await;
    let first = subscribe(&store, &ursula(), &rust, 0).await;
    let unsubscribing = ended(&first, SubscriptionStatus::Unsubscribed);
    assert_matches!(
        store
            .end_subscription(&unsubscribing, &unsubscribed(&unsubscribing))
            .await,
        Ok(EndOutcome::Ended)
    );
    let email = first.subscriber().email();

    // Only the ended one so far: it is still the latest.
    let latest = store
        .find_latest_subscription_by_email(rust.id(), email)
        .await
        .unwrap()
        .expect("the ended subscription");
    assert_eq!(latest.id(), first.id());
    assert_eq!(latest.status(), SubscriptionStatus::Unsubscribed);
    assert!(latest.ended_at().is_some());

    // Subscribing again makes the new Pending one the latest.
    let second = Subscription::pending(first.subscriber().clone(), *rust.id());
    assert_ok!(
        store
            .insert_subscription(
                &second,
                &ConfirmationToken::generate(),
                Some(first.id()),
                1,
                &requested(&second),
                &confirmation_request(&second, &ConfirmationToken::generate())
            )
            .await
    );
    let latest = store
        .find_latest_subscription_by_email(rust.id(), email)
        .await
        .unwrap()
        .expect("the newest subscription");
    assert_eq!(latest.id(), second.id());
    assert_eq!(latest.status(), SubscriptionStatus::Pending);
    assert_eq!(latest.ended_at(), None);
    assert_eq!(latest.subscriber().email(), email);

    // Other Newsletters, other emails and unknown ids find nothing.
    assert!(
        store
            .find_latest_subscription_by_email(haskell.id(), email)
            .await
            .unwrap()
            .is_none()
    );
    let other = EmailAddress::new("nobody@example.com").unwrap();
    assert!(
        store
            .find_latest_subscription_by_email(rust.id(), &other)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .find_subscription(&jarida_lib::domain::newsletter::entities::id::SubscriptionId::new())
            .await
            .unwrap()
            .is_none()
    );
    assert_no_unmatched_changes(&db).await;
}

// Unpublished Newsletters.

/// An Unpublished Newsletter takes no new Subscription, new or resent, like a Draft.
#[tokio::test]
async fn subscribing_to_an_unpublished_newsletter_is_unavailable() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;
    let mut pending = subscribe(&store, &ursula(), &newsletter, 0).await;

    newsletters.unpublish(&mut newsletter).await;

    let octavia = Subscriber::new(
        SubscriberName::new("Octavia").unwrap(),
        EmailAddress::new("octavia@example.com").unwrap(),
    );
    let new = Subscription::pending(octavia, *newsletter.id());
    assert_matches!(
        store
            .insert_subscription(
                &new,
                &ConfirmationToken::generate(),
                None,
                0,
                &requested(&new),
                &confirmation_request(&new, &ConfirmationToken::generate())
            )
            .await,
        Err(SubscribeError::NewsletterUnavailable)
    );
    pending.request_confirmation_again();
    assert_matches!(
        store
            .renew_confirmation_request(
                &pending,
                &ConfirmationToken::generate(),
                1,
                &resent(&pending),
                &confirmation_request(&pending, &ConfirmationToken::generate())
            )
            .await,
        Err(SubscribeError::NewsletterUnavailable)
    );

    assert_eq!(subscription_count(&db).await, 1);
    assert_eq!(count(&db, "SELECT count(*) FROM subscribers").await, 1);
    assert_no_unmatched_changes(&db).await;
}

/// Confirm, Unsubscribe and Removal stay allowed while the Newsletter is Unpublished.
#[tokio::test]
async fn a_pending_subscriber_of_an_unpublished_newsletter_can_confirm() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;
    let mut pending = subscribe(&store, &ursula(), &newsletter, 0).await;
    let octavia = Subscriber::new(
        SubscriberName::new("Octavia").unwrap(),
        EmailAddress::new("octavia@example.com").unwrap(),
    );
    let leaving = subscribe(&store, &octavia, &newsletter, 0).await;
    let nnedi = Subscriber::new(
        SubscriberName::new("Nnedi").unwrap(),
        EmailAddress::new("nnedi@example.com").unwrap(),
    );
    let to_remove = subscribe(&store, &nnedi, &newsletter, 0).await;

    newsletters.unpublish(&mut newsletter).await;

    pending
        .confirm(
            &chrono::Utc::now(),
            &ConfirmationWindow::from_hours(24).unwrap(),
        )
        .unwrap();
    assert_ok!(
        store
            .update_subscription_status(&pending, &confirmed(&pending))
            .await
    );
    assert_eq!(status_of(&db, &pending).await, "confirmed");

    for (subscription, status) in [
        (leaving, SubscriptionStatus::Unsubscribed),
        (to_remove, SubscriptionStatus::Removed),
    ] {
        let stopped = ended(&subscription, status);
        let event = match status {
            SubscriptionStatus::Removed => removed(&stopped, &newsletter),
            _ => unsubscribed(&stopped),
        };
        assert_matches!(
            store.end_subscription(&stopped, &event).await,
            Ok(EndOutcome::Ended)
        );
        assert_eq!(status_of(&db, &stopped).await, status.as_str());
    }
    assert_no_unmatched_changes(&db).await;
}

/// A Subscribe write holds the Newsletter's row `FOR SHARE` until it commits, and an Unpublish
/// takes it `FOR NO KEY UPDATE`, so the Unpublish waits and no Subscribe slips in after it.
#[tokio::test]
async fn an_unpublish_waits_for_an_in_flight_subscribe() {
    let db = spawn_db().await;
    let newsletters = TestNewsletters::new(&db).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;

    // Stand in for a Subscribe write that has locked the Newsletter and is about to write.
    let mut subscribe = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM newsletters WHERE id = $1 FOR SHARE")
        .bind(newsletter.id().as_uuid())
        .execute(&mut *subscribe)
        .await
        .expect("Failed to lock the newsletter.");

    let unpublishing = tokio::spawn({
        let newsletters = newsletters.clone();
        async move { newsletters.unpublish(&mut newsletter).await }
    });
    wait_until_blocked(&db, "FOR NO KEY UPDATE", &unpublishing).await;
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM newsletters WHERE status = 'published'"
        )
        .await,
        1
    );

    subscribe
        .commit()
        .await
        .expect("Failed to release the lock.");

    unpublishing.await.expect("the unpublish task panicked");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM newsletters WHERE status = 'unpublished'"
        )
        .await,
        1
    );
    assert_no_unmatched_changes(&db).await;
}

/// The outbox rows of every kind, as `(id, subject_id)`.
async fn outbox_rows(db: &TestDb) -> Vec<(uuid::Uuid, uuid::Uuid)> {
    sqlx::query_as("SELECT id, subject_id FROM outbox_messages ORDER BY seq")
        .fetch_all(&db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn an_insert_and_a_renewal_each_record_their_outbox_message_with_the_token() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let mut subscription = Subscription::pending(ursula(), *newsletter.id());
    let first = ConfirmationToken::generate();
    let first_message = confirmation_request(&subscription, &first);
    assert_ok!(
        store
            .insert_subscription(
                &subscription,
                &first,
                None,
                0,
                &requested(&subscription),
                &first_message
            )
            .await
    );
    subscription.request_confirmation_again();
    let second = ConfirmationToken::generate();
    let second_message = confirmation_request(&subscription, &second);
    assert_ok!(
        store
            .renew_confirmation_request(
                &subscription,
                &second,
                1,
                &resent(&subscription),
                &second_message
            )
            .await
    );

    let subject = subscription.id().as_uuid();
    assert_eq!(
        outbox_rows(&db).await,
        vec![
            (first_message.id().as_uuid(), subject),
            (second_message.id().as_uuid(), subject)
        ]
    );
    let tokens: Vec<String> =
        sqlx::query_scalar("SELECT payload ->> 'token' FROM outbox_messages ORDER BY seq")
            .fetch_all(&db.pool())
            .await
            .unwrap();
    assert_eq!(tokens, vec![first.to_string(), second.to_string()]);
}

#[tokio::test]
async fn a_refused_write_records_no_outbox_message() {
    let db = spawn_db().await;
    let store = store(&db);
    let newsletter = published_newsletter(&db, "Weekly Rust").await;
    let expired = subscribe(&store, &ursula(), &newsletter, 0).await;
    let before = outbox_rows(&db).await;
    assert_eq!(before.len(), 1);

    let stale = Subscription::pending(expired.subscriber().clone(), *newsletter.id());
    let refused = store
        .insert_subscription(
            &stale,
            &ConfirmationToken::generate(),
            None,
            1,
            &requested(&stale),
            &confirmation_request(&stale, &ConfirmationToken::generate()),
        )
        .await;

    assert_matches!(refused, Err(SubscribeError::ChangedConcurrently { .. }));
    assert_eq!(outbox_rows(&db).await, before);
}
