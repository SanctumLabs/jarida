//! The Postgres adapter for the subscription datastore port, run as the runtime role
//! `jarida_app`. Rows are read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use claims::{assert_matches, assert_ok};
use jarida_lib::domain::newsletter::entities::subscriber::Subscriber;
use jarida_lib::domain::newsletter::entities::subscription::Subscription;
use jarida_lib::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use jarida_lib::domain::newsletter::ports::subscription_datastore::SubscriptionDatastorePort;
use jarida_lib::domain::newsletter::values::confirmation_token::ConfirmationToken;
use jarida_lib::domain::newsletter::values::subscriber_name::SubscriberName;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::subscription_datastore::SubscriptionDatastore;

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

async fn subscription_count(db: &TestDb) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM subscriptions")
        .fetch_one(&db.pool())
        .await
        .expect("Failed to count subscriptions.")
}

/// Two Subscribes after the Subscriber's Subscription Expired. Both read the Expired one as the
/// latest; the loser reads the Confirmation Request count only after the winner committed, so its
/// count matches. Its insert must still be refused, because the latest Subscription it saw is no
/// longer the latest.
#[tokio::test]
async fn an_insert_that_saw_a_stale_latest_subscription_is_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let expired = Subscription::pending(ursula());
    assert_ok!(
        store
            .insert_subscription(&expired, &ConfirmationToken::generate(), None, 0)
            .await
    );
    let winner = Subscription::pending(expired.subscriber().clone());
    assert_ok!(
        store
            .insert_subscription(
                &winner,
                &ConfirmationToken::generate(),
                Some(expired.id()),
                1
            )
            .await
    );

    let loser = Subscription::pending(expired.subscriber().clone());
    let stale = store
        .insert_subscription(
            &loser,
            &ConfirmationToken::generate(),
            Some(expired.id()),
            2,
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
    let expired = Subscription::pending(ursula());
    assert_ok!(
        store
            .insert_subscription(&expired, &ConfirmationToken::generate(), None, 0)
            .await
    );

    let next = Subscription::pending(expired.subscriber().clone());
    assert_ok!(
        store
            .insert_subscription(&next, &ConfirmationToken::generate(), Some(expired.id()), 1)
            .await
    );

    assert_eq!(subscription_count(&db).await, 2);
}
