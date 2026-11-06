//! End-to-end checks of Subscribe against a real Postgres. Request validation and the error to
//! status-code mapping are covered by the handler's in-process tests.

use crate::conf::test_app::spawn_app;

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

async fn post_subscribe(address: &str, body: &'static str) -> u16 {
    reqwest::Client::new()
        .post(format!("{address}/api/v1/subscriptions"))
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .expect("Failed to execute request.")
        .status()
        .as_u16()
}

#[tokio::test]
async fn subscribe_persists_a_pending_subscription() {
    let test_app = spawn_app().await;

    assert_eq!(
        200,
        post_subscribe(&test_app.get_address(), VALID_BODY).await
    );

    let saved: (String, String, String) = sqlx::query_as(
        "SELECT b.email, b.name, s.status \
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
            "pending".to_string()
        )
    );
}

#[tokio::test]
async fn subscribe_returns_409_when_the_subscription_is_confirmed() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();

    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    let token: String = sqlx::query_scalar("SELECT token FROM subscription_tokens")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the confirmation token.");
    assert_eq!(200, get_confirm(&address, &token).await);

    assert_eq!(409, post_subscribe(&address, VALID_BODY).await);

    let subscribers: i64 = sqlx::query_scalar("SELECT count(*) FROM subscribers")
        .fetch_one(&test_app.get_test_db().pool())
        .await
        .expect("Failed to count subscribers.");
    assert_eq!(subscribers, 1);
}

#[tokio::test]
async fn subscribing_again_after_expiry_reuses_the_subscriber_with_the_new_name() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    let first_token: String = sqlx::query_scalar("SELECT token FROM subscription_tokens")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the first confirmation token.");

    // Let the first Subscription's 24-hour Confirmation Window pass.
    expire_subscriptions(&pool).await;

    let renamed = r#"{"name": "Ursula K. Le Guin", "email": "ursula_le_guin@example.com"}"#;
    assert_eq!(200, post_subscribe(&address, renamed).await);

    let subscribers: Vec<(String, String)> = sqlx::query_as("SELECT email, name FROM subscribers")
        .fetch_all(&pool)
        .await
        .expect("Failed to fetch subscribers.");
    assert_eq!(
        subscribers,
        vec![(
            "ursula_le_guin@example.com".to_string(),
            "Ursula K. Le Guin".to_string()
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

#[tokio::test]
async fn subscribing_again_while_pending_resends_and_the_new_token_confirms() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    let renamed = r#"{"name": "Ursula K. Le Guin", "email": "ursula_le_guin@example.com"}"#;

    assert_eq!(200, post_subscribe(&address, renamed).await);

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
    assert_eq!(name, "Ursula K. Le Guin");

    assert_eq!(200, get_confirm(&address, &tokens[1].0).await);
    let status: String = sqlx::query_scalar("SELECT status FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscription status.");
    assert_eq!(status, "confirmed");
}

#[tokio::test]
async fn concurrent_subscribes_after_expiry_create_only_one_new_subscription() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    expire_subscriptions(&pool).await;

    // A double-clicked form: both requests see the Expired Subscription as the latest.
    let (first, second) = tokio::join!(
        post_subscribe(&address, VALID_BODY),
        post_subscribe(&address, VALID_BODY)
    );

    // The loser re-reads and becomes a resend for the winner's new Pending Subscription.
    assert_eq!((first, second), (200, 200));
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
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    // The default limit is 3 Confirmation Requests an hour.
    for _ in 0..3 {
        assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    }

    let refused = reqwest::Client::new()
        .post(format!("{address}/api/v1/subscriptions"))
        .header("Content-Type", "application/json")
        .body(VALID_BODY)
        .send()
        .await
        .expect("Failed to execute request.");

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
    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
}
