//! End to end: a Subscriber unsubscribes, and an Admin looks up and removes a Subscription,
//! against a real Postgres through the composed server. Status-code mapping and request
//! validation are covered by the handlers' in-process tests.

use crate::conf::test_app::{TestApp, spawn_app};
use jarida_lib::app::cli;
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use uuid::Uuid;

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str = include_str!("../../scripts/database/audit/unmatched_changes.sql");

const OWNER_EMAIL: &str = "owner@example.com";
const OWNER_PASSWORD: &str = "correct horse battery";
const OS_USER: &str = "ops";
const SUBSCRIBER_EMAIL: &str = "ursula_le_guin@example.com";

/// Sends a JSON request, with the Owner's bearer token when given.
async fn send(
    app: &TestApp,
    method: Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Response {
    let mut request = Client::new().request(method, format!("{}/api/v1{path}", app.get_address()));
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    request.send().await.expect("Failed to execute request.")
}

async fn json_of(response: Response, expected_status: u16) -> Value {
    assert_eq!(response.status().as_u16(), expected_status);
    response.json().await.expect("The response is not JSON.")
}

/// Creates the Owner with the command line and logs them in; returns the Access Token.
async fn owner_token(app: &TestApp) -> String {
    cli::create_owner(app.configuration(), OWNER_EMAIL, OWNER_PASSWORD, OS_USER)
        .await
        .expect("Failed to create the owner.");
    let login = send(
        app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": OWNER_EMAIL, "password": OWNER_PASSWORD})),
    )
    .await;
    json_of(login, 200).await["data"]["access_token"]
        .as_str()
        .expect("no data.access_token")
        .to_string()
}

/// Creates and publishes a Newsletter, and returns its id.
async fn published_newsletter(app: &TestApp, token: &str) -> String {
    let created = send(
        app,
        Method::POST,
        "/admin/newsletters",
        Some(token),
        Some(json!({"name": "Weekly Rust", "description": "Notes on the week"})),
    )
    .await;
    let id = json_of(created, 201).await["data"]["id"]
        .as_str()
        .expect("no data.id")
        .to_string();
    let published = send(
        app,
        Method::POST,
        &format!("/admin/newsletters/{id}/publish"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(published.status().as_u16(), 200);
    id
}

async fn subscribe(app: &TestApp, newsletter_id: &str) -> u16 {
    send(
        app,
        Method::POST,
        &format!("/newsletters/{newsletter_id}/subscriptions"),
        None,
        Some(json!({"name": "le guin", "email": SUBSCRIBER_EMAIL})),
    )
    .await
    .status()
    .as_u16()
}

/// Confirms with the latest Confirmation Token the Subscriber was emailed.
async fn confirm_latest(app: &TestApp) -> u16 {
    let token = app
        .confirmation_tokens(SUBSCRIBER_EMAIL)
        .await
        .pop()
        .expect("No confirmation email was sent.");
    send(
        app,
        Method::GET,
        &format!("/subscriptions/confirm?token={token}"),
        None,
        None,
    )
    .await
    .status()
    .as_u16()
}

/// The id of the Subscriber's latest Subscription. The subscribe response carries no ids.
async fn latest_subscription_id(app: &TestApp) -> Uuid {
    sqlx::query_scalar(
        "SELECT s.id FROM subscriptions s JOIN subscribers b ON b.id = s.subscriber_id \
         WHERE b.email = $1 ORDER BY s.subscribed_at DESC, s.id DESC LIMIT 1",
    )
    .bind(SUBSCRIBER_EMAIL)
    .fetch_one(&app.get_test_db().pool())
    .await
    .expect("Failed to read the subscription.")
}

async fn stored_status(app: &TestApp, subscription_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM subscriptions WHERE id = $1")
        .bind(subscription_id)
        .fetch_one(&app.get_test_db().pool())
        .await
        .expect("Failed to read the subscription.")
}

async fn event_count(app: &TestApp, action: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE action = $1")
        .bind(action)
        .fetch_one(&app.get_test_db().pool())
        .await
        .expect("Failed to count the audit events.")
}

async fn unsubscribe(app: &TestApp, subscription_id: Uuid) -> Response {
    send(
        app,
        Method::POST,
        "/subscriptions/unsubscribe",
        None,
        Some(json!({"token": app.unsubscribe_token(subscription_id)})),
    )
    .await
}

#[tokio::test]
async fn a_subscriber_unsubscribes_and_can_subscribe_again() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let first = latest_subscription_id(&app).await;

    let response = unsubscribe(&app, first).await;

    let body = json_of(response, 200).await;
    assert_eq!(body["data"]["status"], "unsubscribed");
    assert_eq!(body["data"]["newsletter_id"], newsletter.as_str());
    assert_eq!(body["data"]["newsletter_name"], "Weekly Rust");
    assert_eq!(stored_status(&app, first).await, "unsubscribed");
    // The old confirmation link no longer works.
    assert_eq!(confirm_latest(&app).await, 410);
    // Subscribing again makes a new Pending Subscription.
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    let second = latest_subscription_id(&app).await;
    assert_ne!(second, first);
    assert_eq!(stored_status(&app, second).await, "pending");
    assert_eq!(stored_status(&app, first).await, "unsubscribed");
}

/// RFC 8058: a mailbox provider POSTs `List-Unsubscribe=One-Click` to the URL in the
/// `List-Unsubscribe` header, with the token in that URL. It ends the Subscription like the
/// page's Unsubscribe, records one Audit Event, and a second press changes nothing.
#[tokio::test]
async fn a_one_click_post_from_a_mailbox_provider_unsubscribes() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let subscription = latest_subscription_id(&app).await;
    let url = format!(
        "{}/api/v1/subscriptions/unsubscribe/one-click?token={}",
        app.get_address(),
        app.unsubscribe_token(subscription)
    );
    let press = || {
        Client::new()
            .post(&url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body("List-Unsubscribe=One-Click")
            .send()
    };

    let first = press().await.expect("Failed to execute request.");
    let second = press().await.expect("Failed to execute request.");

    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(second.status().as_u16(), 200);
    assert_eq!(stored_status(&app, subscription).await, "unsubscribed");
    assert_eq!(event_count(&app, "subscription.unsubscribed").await, 1);
}

#[tokio::test]
async fn an_unsubscribe_survives_a_restore() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let subscription = latest_subscription_id(&app).await;
    let deleted = send(
        &app,
        Method::DELETE,
        &format!("/admin/newsletters/{newsletter}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(deleted.status().as_u16(), 200);

    let response = unsubscribe(&app, subscription).await;

    assert_eq!(
        json_of(response, 200).await["data"]["status"],
        "unsubscribed"
    );
    let restored = send(
        &app,
        Method::POST,
        &format!("/admin/newsletters/{newsletter}/restore"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(restored.status().as_u16(), 200);
    assert_eq!(stored_status(&app, subscription).await, "unsubscribed");
}

#[tokio::test]
async fn an_admin_looks_up_and_removes_a_subscriber() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let subscription = latest_subscription_id(&app).await;

    let lookup = send(
        &app,
        Method::POST,
        &format!("/admin/newsletters/{newsletter}/subscriptions/lookup"),
        Some(&owner),
        Some(json!({"email": SUBSCRIBER_EMAIL})),
    )
    .await;
    let found = json_of(lookup, 200).await;
    assert_eq!(found["data"]["subscription_id"], subscription.to_string());
    assert_eq!(found["data"]["status"], "confirmed");
    assert!(found["data"]["ended_at"].is_null());

    let removal_path =
        format!("/admin/newsletters/{newsletter}/subscriptions/{subscription}/removal");
    let removed = send(
        &app,
        Method::POST,
        &removal_path,
        Some(&owner),
        Some(json!({"reason": "asked by email"})),
    )
    .await;
    let removed = json_of(removed, 200).await;
    assert_eq!(removed["data"]["status"], "removed");
    assert!(removed["data"]["ended_at"].is_string());
    let again = send(&app, Method::POST, &removal_path, Some(&owner), None).await;
    assert_eq!(json_of(again, 200).await["data"]["status"], "removed");

    assert_eq!(event_count(&app, "subscription.removed").await, 1);
    assert_eq!(stored_status(&app, subscription).await, "removed");
    // A removed Subscription cannot be confirmed.
    assert_eq!(confirm_latest(&app).await, 410);
}

#[tokio::test]
async fn the_whole_flow_leaves_no_unmatched_changes() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let first = latest_subscription_id(&app).await;
    assert_eq!(unsubscribe(&app, first).await.status().as_u16(), 200);
    assert_eq!(unsubscribe(&app, first).await.status().as_u16(), 200);
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    let second = latest_subscription_id(&app).await;
    let removal = send(
        &app,
        Method::POST,
        &format!("/admin/newsletters/{newsletter}/subscriptions/{second}/removal"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(removal.status().as_u16(), 200);
    assert_eq!(event_count(&app, "subscription.unsubscribed").await, 1);

    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&app.get_test_db().pool())
        .await
        .expect("Failed to run the detection query.");

    assert!(unmatched.is_empty(), "unmatched changes: {unmatched:?}");
}

#[tokio::test]
async fn a_token_with_a_forged_mac_is_404_and_changes_nothing() {
    let app = spawn_app().await;
    let owner = owner_token(&app).await;
    let newsletter = published_newsletter(&app, &owner).await;
    assert_eq!(subscribe(&app, &newsletter).await, 202);
    assert_eq!(confirm_latest(&app).await, 200);
    let subscription = latest_subscription_id(&app).await;
    // A valid Subscription id with a MAC of the right shape that was not made with the key.
    let forged = format!("{subscription}.{}", "0".repeat(64));

    let response = send(
        &app,
        Method::POST,
        "/subscriptions/unsubscribe",
        None,
        Some(json!({"token": forged})),
    )
    .await;

    assert_eq!(response.status().as_u16(), 404);
    assert_eq!(stored_status(&app, subscription).await, "confirmed");
    assert_eq!(event_count(&app, "subscription.unsubscribed").await, 0);
}
