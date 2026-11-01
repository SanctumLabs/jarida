use crate::conf::test_app::spawn_app;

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

    let saved: (String, String) = sqlx::query_as("SELECT email, name FROM subscriptions")
        .fetch_one(&test_app.get_test_db().pool())
        .await
        .expect("Failed to fetch saved subscription.");

    assert_eq!(saved.0, "ursula_le_guin@gmail.com");
    assert_eq!(saved.1, "le guin");
}

#[tokio::test]
async fn subscribe_returns_409_when_email_is_already_subscribed() {
    let test_app = spawn_app().await;
    let client = reqwest::Client::new();
    let address = test_app.get_address();

    let body = r#"{"name": "le guin", "email": "ursula_le_guin@gmail.com"}"#;

    let mut statuses = Vec::new();
    for _ in 0..2 {
        let response = client
            .post(format!("{}/api/v1/subscriptions", address))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.");
        statuses.push(response.status().as_u16());
    }

    assert_eq!(vec![200, 409], statuses);
}

#[tokio::test]
async fn subscribe_returns_400_when_data_is_missing() {
    let test_app = spawn_app().await;
    let client = reqwest::Client::new();
    let address = test_app.get_address();

    let test_cases = vec![
        (r#"{"name": "le guin"}"#, "missing the email"),
        (
            r#"{"email": "ursula_le_guin@gmail.com"}"#,
            "missing the name",
        ),
        ("{}", "missing both name and email"),
    ];

    for (invalid_body, error_message) in test_cases {
        let response = client
            .post(format!("{}/api/v1/subscriptions", address))
            .header("Content-Type", "application/json")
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

#[tokio::test]
async fn subscribe_returns_400_when_fields_are_present_but_invalid() {
    let test_app = spawn_app().await;
    let client = reqwest::Client::new();
    let address = test_app.get_address();

    let test_cases = vec![
        (
            r#"{"name": "", "email": "ursula_le_guin@gmail.com"}"#,
            "empty name",
        ),
        (r#"{"name": "Ursula", "email": ""}"#, "empty email"),
        (
            r#"{"name": "Ursula", "email": "definitely-not-an-email"}"#,
            "invalid email",
        ),
    ];

    for (body, description) in test_cases {
        let response = client
            .post(format!("{}/api/v1/subscriptions", address))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.");

        assert_eq!(
            400,
            response.status().as_u16(),
            "The API did not return a 400 Bad Request when the payload was {}.",
            description
        );
    }
}
