use crate::conf::test_app::spawn_app;
use sqlx::Executor;

#[tokio::test]
async fn subscribe_returns_200_for_valid_request_data() {
    let test_app = spawn_app().await;
    let client = reqwest::Client::new();
    let address = test_app.get_address();

    let body = r#"{"name": "le guin", "email": "ursula_le_guin@gmail.com"}"#;

    let response = client
        .post(format!("{}/api/v1/subscriptions", address))
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .expect("Failed to execute request.");

    assert_eq!(200, response.status().as_u16());

    // FIXME: that that actual record is saved
    // let test_db = test_app.get_test_db();
    // let connection = test_db.pool();
    //
    // let saved = connection
    //     .execute(sqlx::query("SELECT email, name FROM subscriptions"))
    //     .await
    //     .expect("Failed to fetch saved subscription.");
    //
    // assert_eq!(saved.rows_affected(), 1);

    // assert_eq!(saved.email, "ursula_le_guin@gmail.com");
    // assert_eq!(saved.name, "le guin");
}

#[tokio::test]
async fn subscribe_returns_400_when_data_is_missing() {
    let test_app = spawn_app().await;
    let client = reqwest::Client::new();
    let address = test_app.get_address();

    let test_cases = vec![
        ("name=le%20guin", "missing the email"),
        ("email=ursula_le_guin%40gmail.com", "missing the name"),
        ("", "missing both name and email"),
    ];

    for (invalid_body, error_message) in test_cases {
        let response = client
            .post(format!("{}/api/v1/subscriptions", address))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(invalid_body)
            .send()
            .await
            .expect("Failed to execute request.");

        assert_eq!(
            400,
            response.status().as_u16(),
            "The API did not fail with 400 Bad Request when the payload was {}.",
            error_message
        );
    }
}
