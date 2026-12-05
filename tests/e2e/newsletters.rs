//! End to end: an Owner manages Newsletters over HTTP while the public subscribes, against a real
//! Postgres and, for images, a real Object Storage, through the composed server. Status-code mapping and
//! request validation are covered by the handlers' in-process tests.

use crate::conf::test_app::{TestApp, spawn_app, spawn_app_with_storage};
use crate::conf::test_storage::BUCKET;
use jarida_lib::app::cli;
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str = include_str!("../../scripts/database/audit/unmatched_changes.sql");

const OWNER_EMAIL: &str = "owner@example.com";
const OWNER_PASSWORD: &str = "correct horse battery";
const OS_USER: &str = "ops";
const SUBSCRIBER_EMAIL: &str = "ursula_le_guin@example.com";

/// The signature every PNG starts with, followed by filler: the server checks the magic bytes only.
fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend([0u8; 120]);
    bytes
}

fn url(app: &TestApp, path: &str) -> String {
    format!("{}/api/v1{path}", app.get_address())
}

/// Sends a JSON request, with the Owner's bearer token when given.
async fn send(
    app: &TestApp,
    method: Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Response {
    let mut request = Client::new().request(method, url(app, path));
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

/// Creates a Draft Newsletter and returns its id.
async fn create(app: &TestApp, token: &str, name: &str) -> String {
    let response = send(
        app,
        Method::POST,
        "/admin/newsletters",
        Some(token),
        Some(json!({"name": name, "description": "Notes on the week"})),
    )
    .await;
    json_of(response, 201).await["data"]["id"]
        .as_str()
        .expect("no data.id")
        .to_string()
}

/// POSTs or DELETEs `/admin/newsletters/{id}{suffix}` and returns the status.
async fn admin_status(app: &TestApp, token: &str, method: Method, id: &str, suffix: &str) -> u16 {
    send(
        app,
        method,
        &format!("/admin/newsletters/{id}{suffix}"),
        Some(token),
        None,
    )
    .await
    .status()
    .as_u16()
}

async fn public_list(app: &TestApp) -> Vec<Value> {
    let response = send(app, Method::GET, "/newsletters", None, None).await;
    json_of(response, 200).await["data"]
        .as_array()
        .expect("data is not a list")
        .clone()
}

async fn public_status(app: &TestApp, id: &str) -> u16 {
    send(app, Method::GET, &format!("/newsletters/{id}"), None, None)
        .await
        .status()
        .as_u16()
}

async fn subscribe(app: &TestApp, id: &str) -> u16 {
    send(
        app,
        Method::POST,
        &format!("/newsletters/{id}/subscriptions"),
        None,
        Some(json!({"name": "le guin", "email": SUBSCRIBER_EMAIL})),
    )
    .await
    .status()
    .as_u16()
}

/// The Confirmation Token in the latest confirmation email the subscriber got.
async fn confirmation_token(app: &TestApp) -> String {
    app.confirmation_tokens(SUBSCRIBER_EMAIL)
        .await
        .pop()
        .expect("No confirmation email was sent.")
}

async fn confirm(app: &TestApp, token: &str) -> u16 {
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

/// Uploads a PNG as the Icon through the pre-signed request, confirms it, and returns its key.
async fn upload_icon(app: &TestApp, token: &str, id: &str) -> String {
    let bytes = png();
    let started = send(
        app,
        Method::POST,
        &format!("/admin/newsletters/{id}/images/icon/uploads"),
        Some(token),
        Some(json!({"content_type": "image/png", "size_bytes": bytes.len()})),
    )
    .await;
    let upload = json_of(started, 201).await["data"].clone();
    let key = upload["object_key"].as_str().expect("no object_key");
    assert!(key.starts_with(&format!("newsletters/{id}/icon/")), "{key}");

    let mut put = Client::new().request(
        upload["method"]
            .as_str()
            .expect("no method")
            .parse()
            .unwrap(),
        upload["url"].as_str().expect("no url"),
    );
    for (name, value) in upload["headers"].as_object().expect("no headers") {
        put = put.header(name, value.as_str().expect("header is not text"));
    }
    let stored = put.body(bytes).send().await.expect("The upload failed.");
    assert!(stored.status().is_success(), "{}", stored.status());

    let confirmed = send(
        app,
        Method::POST,
        &format!("/admin/newsletters/{id}/images/icon"),
        Some(token),
        Some(json!({"object_key": key})),
    )
    .await;
    json_of(confirmed, 200).await;
    key.to_string()
}

fn public_url(app: &TestApp, key: &str) -> String {
    format!("{}/{key}", app.configuration().storage.cdn_base_url)
}

/// Makes `id`'s Deletion `days` older, as the database owner. The transaction names an actor the
/// detection query exempts (as a migration would), so the backdating is not an unmatched change.
async fn backdate_deletion(app: &TestApp, id: &str, days: i32) {
    let mut tx = app.get_test_db().pool().begin().await.unwrap();
    sqlx::query("SELECT set_config('jarida.actor', 'migration:test-backdate', true)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE newsletters SET deleted_at = deleted_at - make_interval(days => $2) \
         WHERE id = $1::uuid",
    )
    .bind(id)
    .bind(days)
    .execute(&mut *tx)
    .await
    .expect("Failed to backdate the deletion.");
    tx.commit().await.unwrap();
}

async fn newsletter_status(app: &TestApp, id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM newsletters WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(&app.get_test_db().pool())
        .await
        .expect("Failed to read the newsletter.")
}

async fn object_exists(app: &TestApp, key: &str) -> bool {
    app.storage()
        .admin()
        .head_object()
        .bucket(BUCKET)
        .key(key)
        .send()
        .await
        .is_ok()
}

#[tokio::test]
async fn a_draft_is_invisible_until_published_then_subscribable() {
    let app = spawn_app().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;

    assert!(public_list(&app).await.is_empty());
    assert_eq!(public_status(&app, &id).await, 404);
    assert_eq!(subscribe(&app, &id).await, 404);

    assert_eq!(
        admin_status(&app, &token, Method::POST, &id, "/publish").await,
        200
    );

    let list = public_list(&app).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["name"], "Weekly Rust");
    assert_eq!(list[0]["slug"], "weekly-rust");
    assert_eq!(public_status(&app, &id).await, 200);
    assert_eq!(subscribe(&app, &id).await, 202);
    assert_eq!(confirm(&app, &confirmation_token(&app).await).await, 200);
}

#[tokio::test]
async fn a_deleted_newsletter_refuses_subscribe_and_confirm_until_restored() {
    let app = spawn_app().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;
    admin_status(&app, &token, Method::POST, &id, "/publish").await;
    assert_eq!(subscribe(&app, &id).await, 202);
    let confirmation = confirmation_token(&app).await;

    assert_eq!(
        admin_status(&app, &token, Method::DELETE, &id, "").await,
        200
    );

    assert_eq!(confirm(&app, &confirmation).await, 410);
    assert_eq!(subscribe(&app, &id).await, 404);
    assert!(public_list(&app).await.is_empty());

    assert_eq!(
        admin_status(&app, &token, Method::POST, &id, "/restore").await,
        200
    );

    assert_eq!(confirm(&app, &confirmation).await, 200);
}

#[tokio::test]
async fn restoring_after_thirty_days_is_410_and_frees_the_name() {
    let app = spawn_app().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;
    admin_status(&app, &token, Method::POST, &id, "/publish").await;
    admin_status(&app, &token, Method::DELETE, &id, "").await;
    backdate_deletion(&app, &id, 31).await;

    assert_eq!(
        admin_status(&app, &token, Method::POST, &id, "/restore").await,
        410
    );

    let again = create(&app, &token, "weekly rust").await;
    assert_ne!(again, id);
    assert_eq!(newsletter_status(&app, &id).await, "purged");
    // Purged, it is hidden from reads, but Restore still answers that it is gone for good.
    assert_eq!(admin_status(&app, &token, Method::GET, &id, "").await, 404);
    assert_eq!(
        admin_status(&app, &token, Method::POST, &id, "/restore").await,
        410
    );
}

#[tokio::test]
async fn an_icon_uploads_through_the_presigned_request_and_shows_its_cdn_url() {
    let app = spawn_app_with_storage().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;
    admin_status(&app, &token, Method::POST, &id, "/publish").await;
    assert!(public_list(&app).await[0]["icon_url"].is_null());

    let key = upload_icon(&app, &token, &id).await;

    let list = public_list(&app).await;
    let icon_url = public_url(&app, &key);
    assert_eq!(list[0]["icon_url"], icon_url.as_str());
    assert!(list[0]["banner_url"].is_null());
    let fetched = Client::new().get(&icon_url).send().await.unwrap();
    assert_eq!(fetched.status().as_u16(), 200);
    assert_eq!(fetched.bytes().await.unwrap().to_vec(), png());
}

#[tokio::test]
async fn replacing_the_icon_deletes_the_old_object() {
    let app = spawn_app_with_storage().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;
    admin_status(&app, &token, Method::POST, &id, "/publish").await;
    let old = upload_icon(&app, &token, &id).await;
    assert!(object_exists(&app, &old).await);

    let new = upload_icon(&app, &token, &id).await;

    assert_ne!(old, new);
    assert!(
        !object_exists(&app, &old).await,
        "the old icon is still stored"
    );
    assert!(object_exists(&app, &new).await);
    assert_eq!(
        public_list(&app).await[0]["icon_url"],
        public_url(&app, &new).as_str()
    );
}

#[tokio::test]
async fn the_whole_flow_leaves_no_unmatched_changes() {
    let app = spawn_app_with_storage().await;
    let token = owner_token(&app).await;
    let id = create(&app, &token, "Weekly Rust").await;
    admin_status(&app, &token, Method::POST, &id, "/publish").await;
    assert_eq!(subscribe(&app, &id).await, 202);
    assert_eq!(confirm(&app, &confirmation_token(&app).await).await, 200);
    upload_icon(&app, &token, &id).await;
    upload_icon(&app, &token, &id).await;
    let update = send(
        &app,
        Method::PATCH,
        &format!("/admin/newsletters/{id}"),
        Some(&token),
        Some(json!({"description": "Notes on the month"})),
    )
    .await;
    assert_eq!(update.status().as_u16(), 200);
    admin_status(&app, &token, Method::DELETE, &id, "").await;
    admin_status(&app, &token, Method::POST, &id, "/restore").await;
    admin_status(&app, &token, Method::DELETE, &id, "").await;
    backdate_deletion(&app, &id, 31).await;
    assert_eq!(
        admin_status(&app, &token, Method::POST, &id, "/restore").await,
        410
    );
    create(&app, &token, "Weekly Rust").await;

    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&app.get_test_db().pool())
        .await
        .expect("Failed to run the detection query.");

    assert!(unmatched.is_empty(), "unmatched changes: {unmatched:?}");
}
