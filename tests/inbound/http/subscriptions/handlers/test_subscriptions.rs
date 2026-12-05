//! End-to-end checks of Subscribe against a real Postgres. Request validation and the error to
//! status-code mapping are covered by the handler's in-process tests.

use crate::conf::test_app::{TestApp, spawn_app};
use crate::conf::test_newsletters::published_newsletter;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

const VALID_BODY: &str = r#"{"name": "le guin", "email": "ursula_le_guin@example.com"}"#;

/// Moves every Subscription and Confirmation Request 25 hours into the past, so each
/// 24-hour Confirmation Window has passed.
async fn expire_subscriptions(pool: &sqlx::PgPool) {
    sqlx::query("UPDATE subscriptions SET subscribed_at = subscribed_at - interval '25 hours'")
        .execute(pool)
        .await
        .expect("Failed to backdate the subscriptions.");
    sqlx::query("UPDATE subscription_tokens SET created_at = created_at - interval '25 hours'")
        .execute(pool)
        .await
        .expect("Failed to backdate the confirmation requests.");
}

async fn get_confirm(address: &str, token: &str) -> u16 {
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

/// The app under test, its address, and the id of a Published Newsletter in it.
async fn spawn_app_with_newsletter() -> (TestApp, String, Uuid) {
    let test_app = spawn_app().await;
    let newsletter = published_newsletter(&test_app.get_test_db(), "Weekly Rust").await;
    let address = test_app.get_address();
    (test_app, address, newsletter.id().as_uuid())
}

async fn send_subscribe(address: &str, newsletter: Uuid, body: &'static str) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!(
            "{address}/api/v1/newsletters/{newsletter}/subscriptions"
        ))
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .expect("Failed to execute request.")
}

async fn post_subscribe(address: &str, newsletter: Uuid, body: &'static str) -> u16 {
    send_subscribe(address, newsletter, body)
        .await
        .status()
        .as_u16()
}

#[tokio::test]
async fn subscribe_persists_a_pending_subscription_to_the_newsletter() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;

    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);

    let saved: (String, String, String, Uuid) = sqlx::query_as(
        "SELECT b.email, b.name, s.status, s.newsletter_id \
         FROM subscriptions s JOIN subscribers b ON b.id = s.subscriber_id",
    )
    .fetch_one(&test_app.get_test_db().pool())
    .await
    .expect("Failed to fetch saved subscription.");

    assert_eq!(
        saved,
        (
            "ursula_le_guin@example.com".to_string(),
            "le guin".to_string(),
            "pending".to_string(),
            newsletter
        )
    );
}

#[tokio::test]
async fn subscribing_to_an_unknown_newsletter_returns_404_and_stores_nothing() {
    let (test_app, address, _) = spawn_app_with_newsletter().await;

    assert_eq!(
        404,
        post_subscribe(&address, Uuid::new_v4(), VALID_BODY).await
    );

    let subscribers: i64 = sqlx::query_scalar("SELECT count(*) FROM subscribers")
        .fetch_one(&test_app.get_test_db().pool())
        .await
        .expect("Failed to count subscribers.");
    assert_eq!(subscribers, 0);
}

#[tokio::test]
async fn subscribe_returns_409_when_the_subscription_is_confirmed() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();

    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    let token: String = sqlx::query_scalar("SELECT token FROM subscription_tokens")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the confirmation token.");
    assert_eq!(200, get_confirm(&address, &token).await);

    assert_eq!(409, post_subscribe(&address, newsletter, VALID_BODY).await);

    let subscribers: i64 = sqlx::query_scalar("SELECT count(*) FROM subscribers")
        .fetch_one(&test_app.get_test_db().pool())
        .await
        .expect("Failed to count subscribers.");
    assert_eq!(subscribers, 1);
}

#[tokio::test]
async fn subscribing_again_after_expiry_reuses_the_subscriber_and_keeps_the_first_name() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    let first_token: String = sqlx::query_scalar("SELECT token FROM subscription_tokens")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the first confirmation token.");

    // Let the first Subscription's 24-hour Confirmation Window pass.
    expire_subscriptions(&pool).await;

    let renamed = r#"{"name": "Ursula K. Le Guin", "email": "ursula_le_guin@example.com"}"#;
    assert_eq!(202, post_subscribe(&address, newsletter, renamed).await);

    // The first Subscriber Name wins.
    let subscribers: Vec<(String, String)> = sqlx::query_as("SELECT email, name FROM subscribers")
        .fetch_all(&pool)
        .await
        .expect("Failed to fetch subscribers.");
    assert_eq!(
        subscribers,
        vec![(
            "ursula_le_guin@example.com".to_string(),
            "le guin".to_string()
        )]
    );
    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status FROM subscriptions ORDER BY subscribed_at")
            .fetch_all(&pool)
            .await
            .expect("Failed to fetch subscriptions.");
    assert_eq!(statuses, vec!["pending", "pending"]);

    // The Expired Subscription can no longer be Confirmed; the new one can.
    let second_token: String =
        sqlx::query_scalar("SELECT token FROM subscription_tokens WHERE token <> $1")
            .bind(&first_token)
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch the second confirmation token.");
    assert_eq!(
        (
            get_confirm(&address, &first_token).await,
            get_confirm(&address, &second_token).await
        ),
        (410, 200)
    );
}

/// Anyone can Subscribe with a victim's email address. The first Subscriber Name wins, so the
/// response must not echo it, nor any id that names the Subscriber or the Subscription.
#[tokio::test]
async fn subscribing_with_someone_elses_email_reveals_nothing_stored() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    let mallory = r#"{"name": "Mallory", "email": "ursula_le_guin@example.com"}"#;

    let response = send_subscribe(&address, newsletter, mallory).await;

    assert_eq!(response.status().as_u16(), 202);
    let body = response.text().await.expect("Failed to read the body.");
    let (subscription_id, subscriber_id): (Uuid, Uuid) =
        sqlx::query_as("SELECT id, subscriber_id FROM subscriptions")
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch the subscription.");
    for stored in [
        "le guin".to_string(),
        subscription_id.to_string(),
        subscriber_id.to_string(),
    ] {
        assert!(!body.contains(&stored), "{stored} leaked: {body}");
    }
    let json: serde_json::Value = serde_json::from_str(&body).expect("The body is not JSON.");
    assert_eq!(
        json["data"],
        serde_json::json!({ "newsletter_id": newsletter.to_string(), "status": "pending" })
    );
}

#[tokio::test]
async fn subscribing_again_while_pending_resends_and_the_new_token_confirms() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    let renamed = r#"{"name": "Ursula K. Le Guin", "email": "ursula_le_guin@example.com"}"#;

    assert_eq!(202, post_subscribe(&address, newsletter, renamed).await);

    let tokens: Vec<(String, uuid::Uuid)> = sqlx::query_as(
        "SELECT token, subscription_id FROM subscription_tokens ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await
    .expect("Failed to fetch confirmation tokens.");
    assert_eq!(tokens.len(), 2);
    assert_eq!(
        tokens[0].1, tokens[1].1,
        "both tokens are for one subscription"
    );
    let name: String = sqlx::query_scalar("SELECT name FROM subscribers")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscriber.");
    assert_eq!(name, "le guin");

    assert_eq!(200, get_confirm(&address, &tokens[1].0).await);
    let status: String = sqlx::query_scalar("SELECT status FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscription status.");
    assert_eq!(status, "confirmed");
}

#[tokio::test]
async fn concurrent_subscribes_after_expiry_create_only_one_new_subscription() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    expire_subscriptions(&pool).await;

    // A double-clicked form: both requests see the Expired Subscription as the latest.
    let (first, second) = tokio::join!(
        post_subscribe(&address, newsletter, VALID_BODY),
        post_subscribe(&address, newsletter, VALID_BODY)
    );

    // The loser re-reads and becomes a resend for the winner's new Pending Subscription.
    assert_eq!((first, second), (202, 202));
    let subscriptions: i64 = sqlx::query_scalar("SELECT count(*) FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to count subscriptions.");
    assert_eq!(subscriptions, 2);
    let new_tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM subscription_tokens t JOIN subscriptions s ON s.id = t.subscription_id \
         WHERE s.subscribed_at > now() - interval '1 hour'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count confirmation tokens.");
    assert_eq!(new_tokens, 2);
}

#[tokio::test]
async fn subscribing_past_the_confirmation_request_limit_returns_429_until_the_period_passes() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    // The default limit is 3 Confirmation Requests an hour.
    for _ in 0..3 {
        assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    }

    let refused = send_subscribe(&address, newsletter, VALID_BODY).await;

    assert_eq!(refused.status().as_u16(), 429);
    let retry_after: u64 = refused
        .headers()
        .get("Retry-After")
        .expect("No Retry-After header.")
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((3590..=3600).contains(&retry_after), "{retry_after}");
    let tokens: i64 = sqlx::query_scalar("SELECT count(*) FROM subscription_tokens")
        .fetch_one(&pool)
        .await
        .expect("Failed to count confirmation tokens.");
    assert_eq!(tokens, 3);

    // An hour later the earlier Confirmation Requests no longer count.
    sqlx::query("UPDATE subscription_tokens SET created_at = created_at - interval '61 minutes'")
        .execute(&pool)
        .await
        .expect("Failed to backdate the confirmation requests.");
    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
}

/// The outbox rows of kind `confirmation_request`, as `(id, subject_id, status, attempts)`.
async fn confirmation_request_rows(pool: &sqlx::PgPool) -> Vec<(Uuid, Uuid, String, i32)> {
    sqlx::query_as(
        "SELECT id, subject_id, status, attempts FROM outbox_messages \
         WHERE kind = 'confirmation_request' ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .expect("Failed to fetch the outbox rows.")
}

#[tokio::test]
async fn the_outbox_row_commits_with_the_subscription() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();

    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);

    let subscription_id: Uuid = sqlx::query_scalar("SELECT id FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscription.");
    let rows = confirmation_request_rows(&pool).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, subscription_id);
}

/// The Resend stand-in answers 503 to every send. Subscribing is still accepted, and the owed
/// Confirmation Request stays pending for the relay to retry.
#[tokio::test]
async fn subscribe_succeeds_while_resend_answers_503() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();
    test_app.email_server().reset().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .respond_with(ResponseTemplate::new(503))
        .mount(test_app.email_server())
        .await;

    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);

    // Wait for the whole 503 round trip: Resend was asked, the attempt failed, and the relay
    // released the row with its next attempt in the future.
    let deadline = Instant::now() + Duration::from_secs(20);
    let row = loop {
        let rows = confirmation_request_rows(&pool).await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        let posts = test_app
            .email_server()
            .received_requests()
            .await
            .expect("Request recording is disabled on the email server.")
            .iter()
            .filter(|request| request.url.path() == "/emails")
            .count();
        let retry_scheduled: bool = sqlx::query_scalar(
            "SELECT claim_id IS NULL AND locked_until IS NULL AND available_at > now() \
             AND last_error IS NOT NULL FROM outbox_messages WHERE kind = 'confirmation_request'",
        )
        .fetch_one(&pool)
        .await
        .expect("Failed to read the outbox row.");
        if posts >= 1 && rows[0].3 >= 1 && retry_scheduled {
            break rows[0].clone();
        }
        assert!(
            Instant::now() < deadline,
            "the 503 round trip never finished: {posts} posts, row {rows:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert_eq!(row.2, "pending");
    let status: String = sqlx::query_scalar("SELECT status FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscription status.");
    assert_eq!(status, "pending");
}

#[tokio::test]
async fn a_confirmation_request_is_delivered_with_its_row_id_as_key() {
    let (test_app, address, newsletter) = spawn_app_with_newsletter().await;
    let pool = test_app.get_test_db().pool();

    assert_eq!(202, post_subscribe(&address, newsletter, VALID_BODY).await);
    test_app.settle_outbox().await;

    let rows = confirmation_request_rows(&pool).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].2, "delivered");
    let requests = test_app
        .email_server()
        .received_requests()
        .await
        .expect("Request recording is disabled on the email server.");
    let keys: Vec<String> = requests
        .iter()
        .filter(|request| request.url.path() == "/emails")
        .map(|request| {
            request
                .headers
                .get("Idempotency-Key")
                .expect("The email has no Idempotency-Key.")
                .to_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(keys, vec![rows[0].0.to_string()]);
}
