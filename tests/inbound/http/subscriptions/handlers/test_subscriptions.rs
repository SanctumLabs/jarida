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
