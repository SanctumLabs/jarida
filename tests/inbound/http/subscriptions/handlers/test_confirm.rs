//! End-to-end check of Confirm against a real Postgres. Token validation and the error to
//! status-code mapping are covered by the handler's in-process tests.

use crate::conf::test_app::spawn_app;

#[tokio::test]
async fn confirming_with_the_stored_token_makes_the_subscription_confirmed() {
    let test_app = spawn_app().await;
    let address = test_app.get_address();
    let pool = test_app.get_test_db().pool();
    let client = reqwest::Client::new();

    let subscribed = client
        .post(format!("{address}/api/v1/subscriptions"))
        .header("Content-Type", "application/json")
        .body(r#"{"name": "le guin", "email": "ursula_le_guin@gmail.com"}"#)
        .send()
        .await
        .expect("Failed to execute request.");
    assert_eq!(subscribed.status().as_u16(), 200);

    let token: String = sqlx::query_scalar(
        "SELECT t.token FROM subscription_tokens t \
         JOIN subscriptions s ON s.id = t.subscription_id \
         JOIN subscribers b ON b.id = s.subscriber_id \
         WHERE b.email = 'ursula_le_guin@gmail.com'",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to fetch the stored confirmation token.");

    let confirmed = client
        .get(format!(
            "{address}/api/v1/subscriptions/confirm?token={token}"
        ))
        .send()
        .await
        .expect("Failed to execute request.");
    assert_eq!(confirmed.status().as_u16(), 200);

    let status: String = sqlx::query_scalar("SELECT status FROM subscriptions")
        .fetch_one(&pool)
        .await
        .expect("Failed to fetch the subscription status.");
    assert_eq!(status, "confirmed");
}
