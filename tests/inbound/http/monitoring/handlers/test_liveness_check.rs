use crate::conf::test_app::spawn_app;

#[tokio::test]
async fn test_liveness_check_with_a_reachable_database() {
    let app = spawn_app().await;
    let client = reqwest::Client::new();

    let response = client
        .get(format!("{}/liveness", app.get_address()))
        .send()
        .await
        .expect("Failed to send request");

    assert!(response.status().is_success());
}
