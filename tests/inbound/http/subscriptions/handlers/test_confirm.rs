//! End-to-end check of Confirm against a real Postgres. Token validation and the error to
//! status-code mapping are covered by the handler's in-process tests.

use crate::conf::test_app::spawn_app;
use crate::conf::test_newsletters::{TestNewsletters, published_newsletter};
use sqlx::PgPool;
use std::time::Duration;

const EMAIL: &str = "ursula_le_guin@example.com";

/// Subscribes Ursula to `newsletter` and returns the Confirmation Token stored for her.
async fn subscribe_and_fetch_token(address: &str, newsletter: uuid::Uuid, pool: &PgPool) -> String {
    let subscribed = reqwest::Client::new()
        .post(format!(
            "{address}/api/v1/newsletters/{newsletter}/subscriptions"
        ))
        .header("Content-Type", "application/json")
        .body(format!(r#"{{"name": "le guin", "email": "{EMAIL}"}}"#))
        .send()
        .await
        .expect("Failed to execute request.");
    assert_eq!(subscribed.status().as_u16(), 202);

    sqlx::query_scalar(
        "SELECT t.token FROM subscription_tokens t \
         JOIN subscriptions s ON s.id = t.subscription_id \
         JOIN subscribers b ON b.id = s.subscriber_id \
         WHERE b.email = $1",
    )
    .bind(EMAIL)
    .fetch_one(pool)
    .await
    .expect("Failed to fetch the stored confirmation token.")
}

async fn confirm(address: &str, token: &str) -> u16 {
    reqwest::Client::new()
        .get(format!(
            "{address}/api/v1/subscriptions/confirm?token={token}"
        ))
        .send()
        .await
        .expect("Failed to execute request.")
        .status()
        .as_u16()
}

async fn subscription_status(pool: &PgPool) -> String {
    sqlx::query_scalar("SELECT status FROM subscriptions")
        .fetch_one(pool)
        .await
        .expect("Failed to fetch the subscription status.")
}

#[tokio::test]
async fn confirming_with_the_stored_token_makes_the_subscription_confirmed() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    let newsletter = published_newsletter(&test_app.get_test_db(), "Weekly Rust").await;

    let token = subscribe_and_fetch_token(&address, newsletter.id().as_uuid(), &pool).await;

    assert_eq!(confirm(&address, &token).await, 200);
    assert_eq!(subscription_status(&pool).await, "confirmed");
}

/// The Subscription stays Pending while its Newsletter is Deleted.
#[tokio::test]
async fn confirming_for_a_deleted_newsletter_returns_410_and_stays_pending() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    let newsletters = TestNewsletters::new(&test_app.get_test_db()).await;
    let mut newsletter = newsletters.published("Weekly Rust").await;
    let token = subscribe_and_fetch_token(&address, newsletter.id().as_uuid(), &pool).await;

    newsletters.delete(&mut newsletter).await;

    assert_eq!(confirm(&address, &token).await, 410);
    assert_eq!(subscription_status(&pool).await, "pending");
}

/// Subscribe writes (including a resend's new Confirmation Token) hold the Subscriber's row lock
/// while they check the Subscription is still Pending. Confirm must wait for that lock, or a
/// resend could record a token for a Subscription that was Confirmed after it looked.
#[tokio::test]
async fn confirming_waits_for_a_subscribe_write_in_progress() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    let newsletter = published_newsletter(&test_app.get_test_db(), "Weekly Rust").await;

    let token = subscribe_and_fetch_token(&address, newsletter.id().as_uuid(), &pool).await;

    // Stand in for a resend that has locked the Subscriber and is about to write.
    let mut resend = pool.begin().await.expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM subscribers WHERE email = $1 FOR UPDATE")
        .bind(EMAIL)
        .execute(&mut *resend)
        .await
        .expect("Failed to lock the subscriber.");

    let confirming = tokio::spawn({
        let address = address.clone();
        async move { confirm(&address, &token).await }
    });

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !confirming.is_finished(),
        "Confirm finished while a Subscribe write held the Subscriber's lock"
    );
    assert_eq!(subscription_status(&pool).await, "pending");

    resend.commit().await.expect("Failed to release the lock.");

    assert_eq!(confirming.await.expect("Confirm task panicked."), 200);
    assert_eq!(subscription_status(&pool).await, "confirmed");
}
