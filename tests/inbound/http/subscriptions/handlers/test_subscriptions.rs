//! End-to-end checks of Subscribe against a real Postgres. Request validation and the error to
//! status-code mapping are covered by the handler's in-process tests.

use crate::conf::test_app::spawn_app;

const VALID_BODY: &str = r#"{"name": "le guin", "email": "ursula_le_guin@gmail.com"}"#;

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
            "ursula_le_guin@gmail.com".to_string(),
            "le guin".to_string(),
            "pending".to_string()
        )
    );
}

#[tokio::test]
async fn subscribe_returns_409_when_email_is_already_subscribed() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();

    let first = post_subscribe(&address, VALID_BODY).await;
    let second = post_subscribe(&address, VALID_BODY).await;

    assert_eq!((200, 409), (first, second));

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
    sqlx::query("UPDATE subscriptions SET subscribed_at = subscribed_at - interval '25 hours'")
        .execute(&pool)
        .await
        .expect("Failed to backdate the subscription.");

    let renamed = r#"{"name": "Ursula K. Le Guin", "email": "ursula_le_guin@gmail.com"}"#;
    assert_eq!(200, post_subscribe(&address, renamed).await);

    let subscribers: Vec<(String, String)> = sqlx::query_as("SELECT email, name FROM subscribers")
        .fetch_all(&pool)
        .await
        .expect("Failed to fetch subscribers.");
    assert_eq!(
        subscribers,
        vec![(
            "ursula_le_guin@gmail.com".to_string(),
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
    let client = reqwest::Client::new();
    let confirm = |token: String| {
        client
            .get(format!(
                "{address}/api/v1/subscriptions/confirm?token={token}"
            ))
            .send()
    };
    let expired = confirm(first_token)
        .await
        .expect("Failed to execute request.");
    let current = confirm(second_token)
        .await
        .expect("Failed to execute request.");
    assert_eq!(
        (expired.status().as_u16(), current.status().as_u16()),
        (410, 200)
    );
}

#[tokio::test]
async fn concurrent_subscribes_after_expiry_create_only_one_new_subscription() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    assert_eq!(200, post_subscribe(&address, VALID_BODY).await);
    sqlx::query("UPDATE subscriptions SET subscribed_at = subscribed_at - interval '25 hours'")
        .execute(&pool)
        .await
        .expect("Failed to backdate the subscription.");

    // A double-clicked form: both requests see the Expired Subscription as the latest.
    let (first, second) = tokio::join!(
        post_subscribe(&address, VALID_BODY),
        post_subscribe(&address, VALID_BODY)
    );

    let mut statuses = [first, second];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    let subscriptions: i64 = sqlx::query_scalar("SELECT count(*) FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to count subscriptions.");
    assert_eq!(subscriptions, 2);
}
