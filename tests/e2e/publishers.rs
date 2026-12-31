//! End to end: people sign up as Publishers, verify their Email Address, are reviewed by an Admin
//! and run their own Newsletters, against a real Postgres through the composed server.
//! Verification Tokens are read from the verification emails the stand-in for Resend received;
//! Publisher emails are recorded in the outbox and sent by its relay after the response, so the
//! tests wait for them. Status-code mapping and request validation are covered by the handlers'
//! in-process tests.

use crate::conf::test_app::{TestApp, spawn_app, spawn_app_with};
use jarida_lib::app::cli;
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use sqlx::Row;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, ResponseTemplate};

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str = include_str!("../../scripts/database/audit/unmatched_changes.sql");

const OWNER_EMAIL: &str = "owner@example.com";
const OWNER_PASSWORD: &str = "correct horse battery";
const ADMIN_EMAIL: &str = "admin@example.com";
const ADMIN_PASSWORD: &str = "staple paper clip tray";
const OS_USER: &str = "ops";
const PUBLISHER_EMAIL: &str = "ada@example.com";
const PUBLISHER_PASSWORD: &str = "analytical engine notes";
const OTHER_EMAIL: &str = "grace@example.com";
const SUBSCRIBER_EMAIL: &str = "ursula_le_guin@example.com";

const INVITE_SUBJECT: &str = "You have been invited to administer Jarida";
const REJECTED_SUBJECT: &str = "Your Jarida publisher profile was not verified";
const VERIFIED_SUBJECT: &str = "Your Jarida publisher profile is verified";
const SUSPENDED_SUBJECT: &str = "Your Jarida publisher account is suspended";
const REINSTATED_SUBJECT: &str = "Your Jarida publisher account is reinstated";

fn url(app: &TestApp, path: &str) -> String {
    format!("{}/api/v1{path}", app.get_address())
}

/// Sends a JSON request, with a bearer token when given.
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

/// Sends a request and returns its status.
async fn status(
    app: &TestApp,
    method: Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> u16 {
    send(app, method, path, bearer, body)
        .await
        .status()
        .as_u16()
}

/// Sends a request, checks its status and returns its `data`.
async fn data(
    app: &TestApp,
    method: Method,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
    expected_status: u16,
) -> Value {
    let response = send(app, method, path, bearer, body).await;
    let actual = response.status().as_u16();
    let body: Value = response.json().await.expect("The response is not JSON.");
    assert_eq!(actual, expected_status, "{path}: {body}");
    body["data"].clone()
}

async fn login(app: &TestApp, email: &str, password: &str) -> String {
    data(
        app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": email, "password": password})),
        200,
    )
    .await["access_token"]
        .as_str()
        .expect("no data.access_token")
        .to_string()
}

/// Staff, both logged in: the Owner the command line creates, and an Admin they invited.
struct Staff {
    owner: String,
    admin: String,
}

async fn staff(app: &TestApp) -> Staff {
    cli::create_owner(app.configuration(), OWNER_EMAIL, OWNER_PASSWORD, OS_USER)
        .await
        .expect("Failed to create the owner.");
    let owner = login(app, OWNER_EMAIL, OWNER_PASSWORD).await;
    data(
        app,
        Method::POST,
        "/admin/accounts",
        Some(&owner),
        Some(json!({"email": ADMIN_EMAIL})),
        201,
    )
    .await;
    let invite = app.wait_for_emails(ADMIN_EMAIL, INVITE_SUBJECT, 1).await;
    let token = invite[0]
        .split_once("token=")
        .expect("The invite has no token.")
        .1
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect::<String>();
    let accepted = status(
        app,
        Method::POST,
        "/auth/invites/accept",
        None,
        Some(json!({"token": token, "password": ADMIN_PASSWORD})),
    )
    .await;
    assert_eq!(accepted, 204);
    let admin = login(app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    Staff { owner, admin }
}

/// Signs `email` up, verifies it with the token from the email, sets the password and logs in.
/// Returns the Publisher's Access Token.
async fn sign_up_and_verify(app: &TestApp, email: &str, display_name: &str) -> String {
    let signed_up = data(
        app,
        Method::POST,
        "/publishers/sign-up",
        None,
        Some(json!({"email": email, "display_name": display_name})),
        202,
    )
    .await;
    assert!(signed_up["message"].is_string(), "{signed_up}");

    let token = app.verification_token(email, 1).await;
    data(
        app,
        Method::POST,
        "/publishers/verify-email",
        None,
        Some(json!({"token": token, "password": PUBLISHER_PASSWORD})),
        200,
    )
    .await;
    login(app, email, PUBLISHER_PASSWORD).await
}

/// Fills in the fields a review needs and asks for one. Returns the Profile.
async fn request_review(app: &TestApp, publisher: &str, legal_name: &str) -> Value {
    let edited = data(
        app,
        Method::PATCH,
        "/publisher/profile",
        Some(publisher),
        Some(json!({
            "legal_name": legal_name,
            "description": "Notes on computing",
            "postal_address": "1 Ngong Road\nNairobi"
        })),
        200,
    )
    .await;
    assert_eq!(edited["review_status"], "not_submitted");
    let requested = data(
        app,
        Method::POST,
        "/publisher/profile/review",
        Some(publisher),
        None,
        200,
    )
    .await;
    assert_eq!(requested["review_status"], "awaiting_review");
    requested
}

/// The id of the Publisher called `display_name` in the review queue.
async fn queued_publisher(app: &TestApp, admin: &str, display_name: &str) -> String {
    let queue = data(
        app,
        Method::GET,
        "/admin/publishers",
        Some(admin),
        None,
        200,
    )
    .await;
    queue
        .as_array()
        .expect("the queue is not a list")
        .iter()
        .find(|p| p["display_name"] == display_name)
        .unwrap_or_else(|| panic!("{display_name} is not in the queue: {queue}"))["id"]
        .as_str()
        .expect("no id")
        .to_string()
}

/// The version of Publisher `id`'s Profile the Admin is shown now: the Viewed Version a verify
/// or reject sends back.
async fn viewed_version(app: &TestApp, admin: &str, id: &str) -> u64 {
    data(
        app,
        Method::GET,
        &format!("/admin/publishers/{id}"),
        Some(admin),
        None,
        200,
    )
    .await["version"]
        .as_u64()
        .expect("no version")
}

/// An Admin review action on Publisher `id`: `verify`, `reject`, `suspend` or `reinstate`. A
/// verify or reject first views the Publisher and sends back the version it was shown. Returns
/// the Profile as the Admin sees it.
async fn review(app: &TestApp, admin: &str, id: &str, action: &str, reason: Option<&str>) -> Value {
    let mut body = reason.map(|r| json!({"reason": r}));
    if matches!(action, "verify" | "reject") {
        let viewed = viewed_version(app, admin, id).await;
        body.get_or_insert_with(|| json!({}))["expected_version"] = json!(viewed);
    }
    data(
        app,
        Method::POST,
        &format!("/admin/publishers/{id}/{action}"),
        Some(admin),
        body,
        200,
    )
    .await
}

/// A Publisher who signed up, verified their address and was verified by the Admin. Returns
/// their Access Token and Account id.
async fn verified_publisher(
    app: &TestApp,
    admin: &str,
    email: &str,
    display_name: &str,
) -> (String, String) {
    let publisher = sign_up_and_verify(app, email, display_name).await;
    request_review(app, &publisher, &format!("{display_name} Legal")).await;
    let id = queued_publisher(app, admin, display_name).await;
    assert_eq!(
        review(app, admin, &id, "verify", None).await["review_status"],
        "verified"
    );
    (publisher, id)
}

/// Creates a Draft Newsletter under `scope` (`/publisher` or `/admin`) and returns its id.
async fn create(app: &TestApp, scope: &str, token: &str, name: &str) -> String {
    data(
        app,
        Method::POST,
        &format!("{scope}/newsletters"),
        Some(token),
        Some(json!({"name": name, "description": "Notes on the week"})),
        201,
    )
    .await["id"]
        .as_str()
        .expect("no data.id")
        .to_string()
}

/// POSTs `/publisher/newsletters/{id}/{action}` and returns the status.
async fn publisher_action(app: &TestApp, publisher: &str, id: &str, action: &str) -> u16 {
    status(
        app,
        Method::POST,
        &format!("/publisher/newsletters/{id}/{action}"),
        Some(publisher),
        None,
    )
    .await
}

async fn public_ids(app: &TestApp) -> Vec<String> {
    data(app, Method::GET, "/newsletters", None, None, 200)
        .await
        .as_array()
        .expect("data is not a list")
        .iter()
        .map(|n| n["id"].as_str().expect("no id").to_string())
        .collect()
}

async fn public_status(app: &TestApp, id: &str) -> u16 {
    status(app, Method::GET, &format!("/newsletters/{id}"), None, None).await
}

/// Subscribes the subscriber to `id` and confirms with the token from the email.
async fn subscribe_and_confirm(app: &TestApp, id: &str) {
    subscribe_and_confirm_as(app, id, SUBSCRIBER_EMAIL).await;
}

/// Subscribes `email` to `id` and confirms with the token from the email.
async fn subscribe_and_confirm_as(app: &TestApp, id: &str, email: &str) {
    let subscribed = status(
        app,
        Method::POST,
        &format!("/newsletters/{id}/subscriptions"),
        None,
        Some(json!({"name": "le guin", "email": email})),
    )
    .await;
    assert_eq!(subscribed, 202);
    let token = app
        .confirmation_tokens(email)
        .await
        .pop()
        .expect("No confirmation email was sent.");
    let confirmed = status(
        app,
        Method::GET,
        &format!("/subscriptions/confirm?token={token}"),
        None,
        None,
    )
    .await;
    assert_eq!(confirmed, 200);
}

async fn subscription_statuses(app: &TestApp, newsletter_id: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT status FROM subscriptions WHERE newsletter_id = $1::uuid")
        .bind(newsletter_id)
        .fetch_all(&app.get_test_db().pool())
        .await
        .expect("Failed to read the subscriptions.")
}

#[tokio::test]
async fn a_publisher_signs_up_verifies_is_reviewed_and_publishes() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let publisher = sign_up_and_verify(&app, PUBLISHER_EMAIL, "Ada").await;

    let id = create(&app, "/publisher", &publisher, "Weekly Engines").await;
    let refused = send(
        &app,
        Method::POST,
        &format!("/publisher/newsletters/{id}/publish"),
        Some(&publisher),
        None,
    )
    .await;
    assert_eq!(refused.status().as_u16(), 403);
    let body: Value = refused.json().await.unwrap();
    assert_eq!(
        body["data"]["message"],
        "your publisher profile must be verified first"
    );

    request_review(&app, &publisher, "Augusta Ada King").await;
    let publisher_id = queued_publisher(&app, &admin, "Ada").await;
    let rejected = review(
        &app,
        &admin,
        &publisher_id,
        "reject",
        Some("Tell us more about what you will publish"),
    )
    .await;
    assert_eq!(rejected["review_status"], "rejected");
    // The Admin opens the rejected Profile before the Publisher edits it.
    let stale = viewed_version(&app, &admin, &publisher_id).await;
    let rejection = app
        .wait_for_emails(PUBLISHER_EMAIL, REJECTED_SUBJECT, 1)
        .await;
    assert!(
        rejection[0].contains("Tell us more about what you will publish"),
        "{}",
        rejection[0]
    );
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        403
    );

    let edited = data(
        &app,
        Method::PATCH,
        "/publisher/profile",
        Some(&publisher),
        Some(json!({"description": "Weekly notes on the Analytical Engine"})),
        200,
    )
    .await;
    assert_eq!(edited["review_status"], "rejected");
    data(
        &app,
        Method::POST,
        "/publisher/profile/review",
        Some(&publisher),
        None,
        200,
    )
    .await;
    // Verifying what the Admin saw before the edit is refused: they never saw the new details.
    let changed = data(
        &app,
        Method::POST,
        &format!("/admin/publishers/{publisher_id}/verify"),
        Some(&admin),
        Some(json!({"expected_version": stale})),
        409,
    )
    .await;
    assert_eq!(
        changed["message"],
        "the publisher profile changed since you viewed it"
    );
    let verified = review(&app, &admin, &publisher_id, "verify", None).await;
    assert_eq!(verified["review_status"], "verified");
    app.wait_for_emails(PUBLISHER_EMAIL, VERIFIED_SUBJECT, 1)
        .await;

    let published = data(
        &app,
        Method::POST,
        &format!("/publisher/newsletters/{id}/publish"),
        Some(&publisher),
        None,
        200,
    )
    .await;
    assert_eq!(published["status"], "published");
    assert_eq!(public_ids(&app).await, vec![id.clone()]);
    assert_eq!(public_status(&app, &id).await, 200);
    let profile = data(
        &app,
        Method::GET,
        "/publisher/profile",
        Some(&publisher),
        None,
        200,
    )
    .await;
    assert_eq!(profile["review_status"], "verified");
    assert_eq!(profile["legal_name"], "Augusta Ada King");
}

#[tokio::test]
async fn re_review_keeps_newsletters_live() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let (publisher, _) = verified_publisher(&app, &admin, PUBLISHER_EMAIL, "Ada").await;
    let live = create(&app, "/publisher", &publisher, "Weekly Engines").await;
    let taken_down = create(&app, "/publisher", &publisher, "Monthly Engines").await;
    for id in [&live, &taken_down] {
        assert_eq!(publisher_action(&app, &publisher, id, "publish").await, 200);
    }
    assert_eq!(
        publisher_action(&app, &publisher, &taken_down, "unpublish").await,
        200
    );

    // A website change is not a re-review; a legal name change is.
    let website = data(
        &app,
        Method::PATCH,
        "/publisher/profile",
        Some(&publisher),
        Some(json!({"website": "https://ada.example.com"})),
        200,
    )
    .await;
    assert_eq!(website["review_status"], "verified");
    let renamed = data(
        &app,
        Method::PATCH,
        "/publisher/profile",
        Some(&publisher),
        Some(json!({"legal_name": "Ada Lovelace"})),
        200,
    )
    .await;
    assert_eq!(renamed["review_status"], "awaiting_re_review");

    assert_eq!(public_ids(&app).await, vec![live.clone()]);
    assert_eq!(public_status(&app, &live).await, 200);
    assert_eq!(
        publisher_action(&app, &publisher, &taken_down, "publish").await,
        403
    );
    // They may still take a live one down.
    assert_eq!(
        publisher_action(&app, &publisher, &live, "unpublish").await,
        200
    );
    assert!(public_ids(&app).await.is_empty());
    // The re-review is at the front of the queue.
    let queue = data(
        &app,
        Method::GET,
        "/admin/publishers",
        Some(&admin),
        None,
        200,
    )
    .await;
    assert_eq!(queue[0]["review_status"], "awaiting_re_review");
}

#[tokio::test]
async fn suspension_takes_their_newsletters_down_and_keeps_subscribers() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let (publisher, publisher_id) = verified_publisher(&app, &admin, PUBLISHER_EMAIL, "Ada").await;
    let id = create(&app, "/publisher", &publisher, "Weekly Engines").await;
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        200
    );
    subscribe_and_confirm(&app, &id).await;

    let suspended = review(&app, &admin, &publisher_id, "suspend", Some("Complaints")).await;
    assert_eq!(suspended["review_status"], "suspended");
    let email = app
        .wait_for_emails(PUBLISHER_EMAIL, SUSPENDED_SUBJECT, 1)
        .await;
    assert!(email[0].contains("Complaints"), "{}", email[0]);

    assert_eq!(public_status(&app, &id).await, 404);
    assert!(public_ids(&app).await.is_empty());
    assert_eq!(subscription_statuses(&app, &id).await, vec!["confirmed"]);
    // Read-only while suspended.
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        403
    );
    let got = data(
        &app,
        Method::GET,
        &format!("/publisher/newsletters/{id}"),
        Some(&publisher),
        None,
        200,
    )
    .await;
    assert_eq!(got["status"], "unpublished");

    let reinstated = review(&app, &admin, &publisher_id, "reinstate", None).await;
    assert_eq!(reinstated["review_status"], "verified");
    app.wait_for_emails(PUBLISHER_EMAIL, REINSTATED_SUBJECT, 1)
        .await;
    // Reinstating leaves the Newsletters unpublished; the Publisher republishes.
    assert_eq!(public_status(&app, &id).await, 404);
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        200
    );
    assert_eq!(public_status(&app, &id).await, 200);
    assert_eq!(public_ids(&app).await, vec![id.clone()]);
    assert_eq!(subscription_statuses(&app, &id).await, vec!["confirmed"]);
}

#[tokio::test]
async fn publishers_cannot_see_each_other() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let (ada, _) = verified_publisher(&app, &admin, PUBLISHER_EMAIL, "Ada").await;
    let (grace, _) = verified_publisher(&app, &admin, OTHER_EMAIL, "Grace").await;
    let theirs = create(&app, "/publisher", &grace, "Compiler Notes").await;
    let unpublished = create(&app, "/publisher", &grace, "Compiler Digest").await;
    assert_eq!(
        publisher_action(&app, &grace, &unpublished, "publish").await,
        200
    );
    assert_eq!(
        publisher_action(&app, &grace, &unpublished, "unpublish").await,
        200
    );
    let staffs = create(&app, "/admin", &admin, "Staff Notes").await;
    let deleted = create(&app, "/publisher", &grace, "Old Notes").await;
    assert_eq!(
        status(
            &app,
            Method::DELETE,
            &format!("/publisher/newsletters/{deleted}"),
            Some(&grace),
            None
        )
        .await,
        200
    );

    for id in [&theirs, &unpublished, &staffs, &deleted] {
        let path = format!("/publisher/newsletters/{id}");
        let attempts = [
            (Method::GET, path.clone(), None),
            (
                Method::PATCH,
                path.clone(),
                Some(json!({"description": "Mine now"})),
            ),
            (Method::POST, format!("{path}/publish"), None),
            (Method::POST, format!("{path}/unpublish"), None),
            (Method::DELETE, path.clone(), None),
            (Method::POST, format!("{path}/restore"), None),
        ];
        for (method, path, body) in attempts {
            let answer = status(&app, method.clone(), &path, Some(&ada), body).await;
            assert_eq!(answer, 404, "{method} {path}");
        }
    }
    let listed = data(
        &app,
        Method::GET,
        "/publisher/newsletters",
        Some(&ada),
        None,
        200,
    )
    .await;
    assert_eq!(listed, json!([]));

    // Nothing Ada tried changed Grace's Newsletters.
    let mine = data(
        &app,
        Method::GET,
        &format!("/publisher/newsletters/{theirs}"),
        Some(&grace),
        None,
        200,
    )
    .await;
    assert_eq!(mine["status"], "draft");
    assert_eq!(mine["description"], "Notes on the week");

    // A Publisher's token is refused on admin routes, whatever their Review Status.
    for path in ["/admin/accounts", "/admin/publishers", "/admin/newsletters"] {
        assert_eq!(
            status(&app, Method::GET, path, Some(&ada), None).await,
            403,
            "{path}"
        );
    }
    assert_eq!(
        status(
            &app,
            Method::POST,
            &format!("/admin/newsletters/{theirs}/publish"),
            Some(&ada),
            None
        )
        .await,
        403
    );
}

/// The id Postgres holds for the Account with `email`.
async fn account_id(app: &TestApp, email: &str) -> String {
    sqlx::query_scalar("SELECT id::text FROM accounts WHERE email = $1")
        .bind(email)
        .fetch_one(&app.get_test_db().pool())
        .await
        .expect("Failed to read the account.")
}

#[tokio::test]
async fn inviting_a_removed_publisher_is_409_and_leaves_them_a_publisher() {
    let app = spawn_app().await;
    let Staff { owner, .. } = staff(&app).await;
    sign_up_and_verify(&app, PUBLISHER_EMAIL, "Ada").await;
    let id = account_id(&app, PUBLISHER_EMAIL).await;
    let removed = status(
        &app,
        Method::DELETE,
        &format!("/admin/accounts/{id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(removed, 204);

    let refused = send(
        &app,
        Method::POST,
        "/admin/accounts",
        Some(&owner),
        Some(json!({"email": PUBLISHER_EMAIL})),
    )
    .await;

    assert_eq!(refused.status().as_u16(), 409);
    let body: Value = refused.json().await.unwrap();
    assert_eq!(
        body["data"]["message"],
        "this address belongs to a publisher account and cannot be invited as an admin"
    );
    let row: (String, String) =
        sqlx::query_as("SELECT role::text, status::text FROM accounts WHERE id = $1::uuid")
            .bind(&id)
            .fetch_one(&app.get_test_db().pool())
            .await
            .expect("Failed to read the account.");
    assert_eq!(row, ("publisher".to_string(), "removed".to_string()));
    let invites: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invites WHERE account_id = $1::uuid")
            .bind(&id)
            .fetch_one(&app.get_test_db().pool())
            .await
            .expect("Failed to count the invites.");
    assert_eq!(invites, 0);
}

#[tokio::test]
async fn the_whole_flow_leaves_no_unmatched_changes() {
    let app = spawn_app().await;
    let Staff { owner, admin } = staff(&app).await;

    // Sign-up, a resend, a sign-up on an existing address, and verification.
    data(
        &app,
        Method::POST,
        "/publishers/sign-up",
        None,
        Some(json!({"email": PUBLISHER_EMAIL, "display_name": "Ada"})),
        202,
    )
    .await;
    // Sign-up runs detached from its 202, so wait for its email before resending, as a person
    // would: otherwise the resend could run first and find no Account.
    app.verification_token(PUBLISHER_EMAIL, 1).await;
    data(
        &app,
        Method::POST,
        "/publishers/resend-verification",
        None,
        Some(json!({"email": PUBLISHER_EMAIL})),
        202,
    )
    .await;
    data(
        &app,
        Method::POST,
        "/publishers/sign-up",
        None,
        Some(json!({"email": ADMIN_EMAIL, "display_name": "Not Ada"})),
        202,
    )
    .await;
    let token = app.verification_token(PUBLISHER_EMAIL, 2).await;
    data(
        &app,
        Method::POST,
        "/publishers/verify-email",
        None,
        Some(json!({"token": token, "password": PUBLISHER_PASSWORD})),
        200,
    )
    .await;
    let publisher = login(&app, PUBLISHER_EMAIL, PUBLISHER_PASSWORD).await;

    // Review: rejected, fixed, verified.
    request_review(&app, &publisher, "Augusta Ada King").await;
    let publisher_id = queued_publisher(&app, &admin, "Ada").await;
    review(&app, &admin, &publisher_id, "reject", Some("Too short")).await;
    data(
        &app,
        Method::PATCH,
        "/publisher/profile",
        Some(&publisher),
        Some(json!({"description": "Longer notes", "country": "GB"})),
        200,
    )
    .await;
    data(
        &app,
        Method::POST,
        "/publisher/profile/review",
        Some(&publisher),
        None,
        200,
    )
    .await;
    review(&app, &admin, &publisher_id, "verify", None).await;

    // Newsletters: published, subscribed to, unpublished, republished, deleted and restored.
    let id = create(&app, "/publisher", &publisher, "Weekly Engines").await;
    let other = create(&app, "/publisher", &publisher, "Monthly Engines").await;
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        200
    );
    assert_eq!(
        publisher_action(&app, &publisher, &other, "publish").await,
        200
    );
    subscribe_and_confirm(&app, &id).await;
    assert_eq!(
        publisher_action(&app, &publisher, &other, "unpublish").await,
        200
    );
    assert_eq!(
        publisher_action(&app, &publisher, &other, "publish").await,
        200
    );
    let deleted = status(
        &app,
        Method::DELETE,
        &format!("/publisher/newsletters/{other}"),
        Some(&publisher),
        None,
    )
    .await;
    assert_eq!(deleted, 200);
    assert_eq!(
        publisher_action(&app, &publisher, &other, "restore").await,
        200
    );
    let unpublished = status(
        &app,
        Method::POST,
        &format!("/admin/newsletters/{other}/unpublish"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(unpublished, 200);

    // Re-review, suspension and reinstatement.
    data(
        &app,
        Method::PATCH,
        "/publisher/profile",
        Some(&publisher),
        Some(json!({"organisation": "Analytical Society"})),
        200,
    )
    .await;
    review(&app, &admin, &publisher_id, "verify", None).await;
    review(&app, &admin, &publisher_id, "suspend", Some("Complaints")).await;
    review(&app, &admin, &publisher_id, "reinstate", None).await;
    assert_eq!(
        publisher_action(&app, &publisher, &id, "publish").await,
        200
    );

    // The Owner removes the Account, which unpublishes its Newsletters.
    assert_eq!(
        status(
            &app,
            Method::DELETE,
            &format!("/admin/accounts/{publisher_id}"),
            Some(&owner),
            None
        )
        .await,
        204
    );
    let after = data(
        &app,
        Method::GET,
        &format!("/admin/newsletters/{id}"),
        Some(&admin),
        None,
        200,
    )
    .await;
    assert_eq!(after["status"], "unpublished");

    let pool = app.get_test_db().pool();
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM change_records \
         WHERE table_name IN ('publisher_profiles', 'verification_tokens')",
    )
    .fetch_one(&pool)
    .await
    .expect("Failed to count the change records.");
    assert!(recorded > 0, "no publisher change was recorded");
    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&pool)
        .await
        .expect("Failed to run the detection query.");
    assert!(unmatched.is_empty(), "unmatched changes: {unmatched:?}");
}

/// The Verification Token is derived at send time and only emailed: neither the first link nor a
/// resent one is in any column of the outbox, the Verification Tokens or the Change Records,
/// however the rows are read.
#[tokio::test]
async fn no_verification_token_is_stored_anywhere() {
    let app = spawn_app().await;
    data(
        &app,
        Method::POST,
        "/publishers/sign-up",
        None,
        Some(json!({"email": PUBLISHER_EMAIL, "display_name": "Ada"})),
        202,
    )
    .await;
    let first = app.verification_token(PUBLISHER_EMAIL, 1).await;
    data(
        &app,
        Method::POST,
        "/publishers/resend-verification",
        None,
        Some(json!({"email": PUBLISHER_EMAIL})),
        202,
    )
    .await;
    let resent = app.verification_token(PUBLISHER_EMAIL, 2).await;
    assert_ne!(first, resent);
    let pool = app.get_test_db().pool();

    // Every column of a row, as text, which covers text and jsonb columns alike.
    for (table, query) in [
        ("outbox_messages", "SELECT t::text FROM outbox_messages t"),
        (
            "verification_tokens",
            "SELECT t::text FROM verification_tokens t",
        ),
        ("change_records", "SELECT t::text FROM change_records t"),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query).fetch_all(&pool).await.unwrap();
        assert!(!rows.is_empty(), "{table} has no rows to check");
        for row in rows {
            for token in [&first, &resent] {
                assert!(
                    !row.contains(token.as_str()),
                    "a verification token is in {table}: {row}"
                );
            }
        }
    }
}

/// How long the test below waits for both review emails to settle. The failed send is retried
/// after the base backoff (10 s, +20 % jitter at most).
const REVIEW_EMAILS_WAIT: Duration = Duration::from_secs(40);

/// The `(id, status, outcome_reason)` of the outbox message of `kind` about `account_id`.
async fn review_row(app: &TestApp, account_id: &str, kind: &str) -> (Uuid, String, Option<String>) {
    let row = sqlx::query(
        "SELECT id, status, outcome_reason FROM outbox_messages \
         WHERE subject_id = $1 AND kind = $2",
    )
    .bind(Uuid::parse_str(account_id).unwrap())
    .bind(kind)
    .fetch_one(&app.get_test_db().pool())
    .await
    .unwrap_or_else(|e| panic!("no {kind} message: {e}"));
    (row.get("id"), row.get("status"), row.get("outcome_reason"))
}

/// How many requests Resend got under the Idempotency-Key `key`.
async fn requests_for(app: &TestApp, key: Uuid) -> usize {
    let key = key.to_string();
    app.email_server()
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| {
            request
                .headers
                .get("Idempotency-Key")
                .is_some_and(|value| value.to_str().is_ok_and(|v| v == key))
        })
        .count()
}

/// An Admin verifies a Publisher, the verified email's first send fails, and the Admin then
/// suspends them. Only the current decision reaches the Publisher: "suspended" is delivered, and
/// "verified", retried after it, is abandoned as superseded without another request. Resend
/// answers 2xx exactly once per delivered row.
///
/// Resend answers 503 to the verified email whenever it is sent. Failing only the first request
/// is not enough: the HTTP client retries a 503 within one send, so the verified email would be
/// accepted on that retry before the suspension is recorded.
#[tokio::test]
async fn verify_then_suspend_with_the_first_send_failing() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let publisher = sign_up_and_verify(&app, PUBLISHER_EMAIL, "Ada").await;
    request_review(&app, &publisher, "Augusta Ada King").await;
    let id = queued_publisher(&app, &admin, "Ada").await;
    // Every earlier email is settled, so Resend gets only the review emails from here.
    app.settle_outbox().await;
    app.email_server().reset().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .and(body_partial_json(json!({"subject": VERIFIED_SUBJECT})))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .mount(app.email_server())
        .await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "test"})))
        .mount(app.email_server())
        .await;
    let pool = app.get_test_db().pool();

    review(&app, &admin, &id, "verify", None).await;
    // Wait for the first send to fail: the row is released with its next attempt in the future.
    let deadline = Instant::now() + REVIEW_EMAILS_WAIT;
    loop {
        let failed: bool = sqlx::query_scalar(
            "SELECT status = 'pending' AND attempts = 1 AND claim_id IS NULL \
             AND available_at > now() AND last_error IS NOT NULL \
             FROM outbox_messages WHERE subject_id = $1 AND kind = 'publisher_verified'",
        )
        .bind(Uuid::parse_str(&id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        if failed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the verified email's first send never failed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // The requests the failed first attempt made, HTTP retries included. No later one may follow.
    let verified_id = review_row(&app, &id, "publisher_verified").await.0;
    let first_attempt = requests_for(&app, verified_id).await;
    assert!(first_attempt >= 1, "the first attempt reached Resend");
    review(&app, &admin, &id, "suspend", Some("Complaints")).await;

    let (verified, suspended) = loop {
        let verified = review_row(&app, &id, "publisher_verified").await;
        let suspended = review_row(&app, &id, "publisher_suspended").await;
        if verified.1 != "pending" && suspended.1 != "pending" {
            break (verified, suspended);
        }
        assert!(
            Instant::now() < deadline,
            "the review emails did not settle within {REVIEW_EMAILS_WAIT:?}: \
             verified {verified:?}, suspended {suspended:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(suspended.1, "delivered", "{suspended:?}");
    assert_eq!(verified.1, "discarded", "{verified:?}");
    let reason = verified.2.expect("a discarded row has a reason");
    assert!(
        reason.starts_with("superseded by publisher_suspended"),
        "{reason}"
    );

    // Every request for the verified email was answered 503, and every other one 2xx.
    let sent: Vec<(Uuid, bool)> = app
        .email_server()
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/emails")
        .map(|request| {
            let key = request
                .headers
                .get("Idempotency-Key")
                .expect("every send carries an Idempotency-Key")
                .to_str()
                .unwrap();
            let body: Value = request.body_json().unwrap();
            (
                Uuid::parse_str(key).unwrap(),
                body["subject"] != VERIFIED_SUBJECT,
            )
        })
        .collect();
    let answered_2xx = |id: Uuid| sent.iter().filter(|(key, ok)| *key == id && *ok).count();
    assert_eq!(answered_2xx(suspended.0), 1, "{sent:?}");
    assert_eq!(answered_2xx(verified.0), 0, "{sent:?}");
    // The retry found the newer email and was abandoned without another request.
    assert_eq!(
        requests_for(&app, verified.0).await,
        first_attempt,
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .all(|(key, _)| *key == suspended.0 || *key == verified.0),
        "{sent:?}"
    );
}

/// A Publisher writes, edits, lists and deletes Draft Issues in their own Newsletter; another
/// Publisher cannot see them; an Admin can read and write them too.
#[tokio::test]
async fn publishers_write_draft_issues_in_their_own_newsletters() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let ada = sign_up_and_verify(&app, PUBLISHER_EMAIL, "Ada").await;
    let grace = sign_up_and_verify(&app, OTHER_EMAIL, "Grace").await;
    let newsletter = create(&app, "/publisher", &ada, "Engine Notes").await;
    let issues = format!("/publisher/newsletters/{newsletter}/issues");

    // An unreviewed Publisher may write Drafts.
    let first = data(
        &app,
        Method::POST,
        &issues,
        Some(&ada),
        Some(json!({"subject": "Issue #1: the engine", "body": "# Hello\n\nIt *works*."})),
        201,
    )
    .await;
    assert_eq!(first["status"], "draft");
    let first_id = first["id"].as_str().expect("no data.id").to_string();
    let second = data(
        &app,
        Method::POST,
        &issues,
        Some(&ada),
        Some(json!({"subject": "Issue #2", "body": "More."})),
        201,
    )
    .await;
    let second_id = second["id"].as_str().expect("no data.id").to_string();

    let edited = data(
        &app,
        Method::PATCH,
        &format!("{issues}/{first_id}"),
        Some(&ada),
        Some(json!({"version": first["version"], "body": "# Hello again"})),
        200,
    )
    .await;
    assert_eq!(edited["subject"], "Issue #1: the engine");
    assert_eq!(edited["body"], "# Hello again");
    assert_eq!(edited["version"], 2);
    // A second save from the same read is refused, and the first edit stays.
    assert_eq!(
        status(
            &app,
            Method::PATCH,
            &format!("{issues}/{first_id}"),
            Some(&ada),
            Some(json!({"version": first["version"], "body": "# A stale copy"})),
        )
        .await,
        409
    );

    let listed = data(&app, Method::GET, &issues, Some(&ada), None, 200).await;
    let ids: Vec<&str> = listed
        .as_array()
        .expect("data is not a list")
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [second_id.as_str(), first_id.as_str()]);

    // Another Publisher sees nothing, whichever scope they use.
    let theirs = format!("/publisher/newsletters/{newsletter}/issues");
    assert_eq!(
        status(&app, Method::GET, &theirs, Some(&grace), None).await,
        404
    );
    assert_eq!(
        status(
            &app,
            Method::GET,
            &format!("{theirs}/{first_id}"),
            Some(&grace),
            None
        )
        .await,
        404
    );

    // An Admin reads and edits them under the admin scope.
    let as_admin = format!("/admin/newsletters/{newsletter}/issues/{second_id}");
    let read = data(&app, Method::GET, &as_admin, Some(&admin), None, 200).await;
    assert_eq!(read["subject"], "Issue #2");
    data(
        &app,
        Method::PATCH,
        &as_admin,
        Some(&admin),
        Some(json!({"version": read["version"], "subject": "Issue #2, edited"})),
        200,
    )
    .await;

    assert_eq!(
        status(
            &app,
            Method::DELETE,
            &format!("{issues}/{first_id}"),
            Some(&ada),
            None
        )
        .await,
        204
    );
    assert_eq!(
        status(
            &app,
            Method::GET,
            &format!("{issues}/{first_id}"),
            Some(&ada),
            None
        )
        .await,
        404
    );

    let pool = app.get_test_db().pool();
    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&pool)
        .await
        .expect("Failed to run the detection query.");
    assert!(unmatched.is_empty(), "unmatched changes: {unmatched:?}");
}

/// GETs Issue `id` of `newsletter` until its status leaves `sending`, and returns it.
async fn settled_issue(app: &TestApp, publisher: &str, newsletter: &str, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let issue = data(
            app,
            Method::GET,
            &format!("/publisher/newsletters/{newsletter}/issues/{id}"),
            Some(publisher),
            None,
            200,
        )
        .await;
        if issue["status"] != "sending" {
            return issue;
        }
        assert!(Instant::now() < deadline, "the issue is still sending");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_owner_sends_an_issue_to_its_confirmed_subscribers() {
    let app = spawn_app().await;
    let Staff { admin, .. } = staff(&app).await;
    let (ada, _) = verified_publisher(&app, &admin, PUBLISHER_EMAIL, "Ada").await;
    let newsletter = create(&app, "/publisher", &ada, "Engine Notes").await;
    let issues = format!("/publisher/newsletters/{newsletter}/issues");
    let draft = data(
        &app,
        Method::POST,
        &issues,
        Some(&ada),
        Some(json!({"subject": "Issue #1", "body": "# Hello\n\nIt *works*."})),
        201,
    )
    .await;
    let id = draft["id"].as_str().expect("no data.id").to_string();
    let send_issue = |token: String, version: Value| {
        let app = &app;
        let uri = format!("{issues}/{id}/send");
        async move {
            status(
                app,
                Method::POST,
                &uri,
                Some(&token),
                Some(json!({ "version": version })),
            )
            .await
        }
    };

    // Not before the Newsletter is Published.
    assert_eq!(send_issue(ada.clone(), draft["version"].clone()).await, 409);
    assert_eq!(
        publisher_action(&app, &ada, &newsletter, "publish").await,
        200
    );
    subscribe_and_confirm(&app, &newsletter).await;

    // Staff may write and Cancel, but not Send.
    assert_eq!(
        status(
            &app,
            Method::POST,
            &format!("/admin/newsletters/{newsletter}/issues/{id}/send"),
            Some(&admin),
            Some(json!({"version": draft["version"]})),
        )
        .await,
        403
    );
    // A version the Issue has moved on from is refused.
    assert_eq!(send_issue(ada.clone(), json!(7)).await, 409);

    let sending = data(
        &app,
        Method::POST,
        &format!("{issues}/{id}/send"),
        Some(&ada),
        Some(json!({"version": draft["version"]})),
        202,
    )
    .await;
    assert_eq!(sending["status"], "sending");
    assert_eq!(
        send_issue(ada.clone(), sending["version"].clone()).await,
        409
    );

    let email = app
        .wait_for_emails(SUBSCRIBER_EMAIL, "Issue #1", 1)
        .await
        .pop()
        .unwrap();
    assert!(email.starts_with("Hello"), "{email}");
    assert!(email.contains("1 Ngong Road\nNairobi"), "{email}");
    assert!(email.contains("Unsubscribe: "), "{email}");

    let sent = settled_issue(&app, &ada, &newsletter, &id).await;
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["audience_count"], 1);
    // Its only email was delivered, so there is nothing left to Cancel.
    assert_eq!(
        status(
            &app,
            Method::POST,
            &format!("/admin/newsletters/{newsletter}/issues/{id}/cancel"),
            Some(&admin),
            None,
        )
        .await,
        409
    );
}

/// A verified Publisher's Published Newsletter with Confirmed Subscribers `readers`, and an Issue
/// with `subject` Sent to them. Returns the Publisher's token, the Newsletter's id and the
/// Issue's id.
async fn send_to_readers(
    app: &TestApp,
    readers: &[String],
    subject: &str,
) -> (String, String, String) {
    let Staff { admin, .. } = staff(app).await;
    let (ada, _) = verified_publisher(app, &admin, PUBLISHER_EMAIL, "Ada").await;
    let newsletter = create(app, "/publisher", &ada, "Engine Notes").await;
    assert_eq!(
        publisher_action(app, &ada, &newsletter, "publish").await,
        200
    );
    for reader in readers {
        subscribe_and_confirm_as(app, &newsletter, reader).await;
    }
    let issues = format!("/publisher/newsletters/{newsletter}/issues");
    let draft = data(
        app,
        Method::POST,
        &issues,
        Some(&ada),
        Some(json!({"subject": subject, "body": "News."})),
        201,
    )
    .await;
    let id = draft["id"].as_str().expect("no data.id").to_string();
    data(
        app,
        Method::POST,
        &format!("{issues}/{id}/send"),
        Some(&ada),
        Some(json!({"version": draft["version"]})),
        202,
    )
    .await;
    (ada, newsletter, id)
}

fn readers(count: usize) -> Vec<String> {
    (0..count)
        .map(|n| format!("reader{n}@example.com"))
        .collect()
}

/// How many of the Issue Emails recorded for the Send ended with `status`.
async fn issue_emails(app: &TestApp, status: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM outbox_messages WHERE kind = 'newsletter_issue' AND status = $1",
    )
    .bind(status)
    .fetch_one(&app.get_test_db().pool())
    .await
    .expect("Failed to count the issue emails.")
}

#[tokio::test]
async fn a_blast_reaches_every_confirmed_subscriber_over_several_batches() {
    // Small batches and chunks, so the blast takes several of each.
    let app = spawn_app_with(|c| {
        c.outbox.bulk.batch_size = 2;
        c.outbox.bulk.concurrency = 2;
        c.issues.fanout_chunk_size = 2;
        c.issues.fanout_poll_interval_milliseconds = 20;
    })
    .await;
    let readers = readers(5);

    let (ada, newsletter, id) = send_to_readers(&app, &readers, "The blast").await;

    for reader in &readers {
        app.wait_for_emails(reader, "The blast", 1).await;
    }
    let sent = settled_issue(&app, &ada, &newsletter, &id).await;
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["audience_count"], 5);
    app.settle_outbox().await;
    assert_eq!(issue_emails(&app, "delivered").await, 5);
    for reader in &readers {
        assert_eq!(app.emails(reader, "The blast").await.len(), 1, "{reader}");
    }
}

#[tokio::test]
async fn a_confirmation_request_is_not_held_up_by_a_blast() {
    // No instance takes bulk work, so the blast stays queued: a Confirmation Request that still
    // goes out was not waiting behind it.
    let app = spawn_app_with(|c| c.outbox.bulk.enabled = false).await;
    let readers = readers(3);
    let (_, newsletter, _) = send_to_readers(&app, &readers, "Queued blast").await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while issue_emails(&app, "pending").await < 3 {
        assert!(
            Instant::now() < deadline,
            "the fan-out did not record the blast"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let subscribed = status(
        &app,
        Method::POST,
        &format!("/newsletters/{newsletter}/subscriptions"),
        None,
        Some(json!({"name": "late", "email": "late@example.com"})),
    )
    .await;
    assert_eq!(subscribed, 202);

    app.wait_for_emails(
        "late@example.com",
        "Confirm your subscription to Engine Notes",
        1,
    )
    .await;
    assert_eq!(issue_emails(&app, "pending").await, 3);
    assert!(app.emails(&readers[0], "Queued blast").await.is_empty());
}

#[tokio::test]
async fn unpublishing_mid_blast_discards_the_rest() {
    // One email at a time, each taking a while, and no cache: the Unpublish lands mid-blast and
    // takes effect at the next batch.
    let app = spawn_app_with(|c| {
        c.outbox.bulk.batch_size = 1;
        c.outbox.bulk.concurrency = 1;
        c.outbox.bulk.state_ttl_seconds = 0;
    })
    .await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .and(body_string_contains("Slow news"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "slow"}))
                .set_delay(Duration::from_millis(300)),
        )
        .with_priority(1)
        .mount(app.email_server())
        .await;
    let readers = readers(6);
    let (ada, newsletter, _) = send_to_readers(&app, &readers, "Slow news").await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while issue_emails(&app, "delivered").await < 1 {
        assert!(Instant::now() < deadline, "no issue email went out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(
        publisher_action(&app, &ada, &newsletter, "unpublish").await,
        200
    );
    app.settle_outbox().await;

    let delivered = issue_emails(&app, "delivered").await;
    let discarded = issue_emails(&app, "discarded").await;
    assert_eq!(delivered + discarded, 6);
    // At most the send in flight at the Unpublish went out after it.
    assert!(delivered <= 2, "{delivered} delivered");
    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT outcome_reason FROM outbox_messages WHERE status = 'discarded'",
    )
    .fetch_all(&app.get_test_db().pool())
    .await
    .unwrap();
    assert_eq!(reasons, vec!["newsletter not published".to_string()]);
}

/// The Issue is already Sent, with its emails recorded but not delivered, when it is Cancelled.
#[tokio::test]
async fn cancelling_a_sent_issue_mid_blast_discards_the_rest() {
    // As above: one slow email at a time and no cache.
    let app = spawn_app_with(|c| {
        c.outbox.bulk.batch_size = 1;
        c.outbox.bulk.concurrency = 1;
        c.outbox.bulk.state_ttl_seconds = 0;
    })
    .await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .and(body_string_contains("Wrong news"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "slow"}))
                .set_delay(Duration::from_millis(300)),
        )
        .with_priority(1)
        .mount(app.email_server())
        .await;
    let readers = readers(6);
    let (ada, newsletter, id) = send_to_readers(&app, &readers, "Wrong news").await;
    let sent = settled_issue(&app, &ada, &newsletter, &id).await;
    assert_eq!(sent["status"], "sent");

    let issue = format!("/publisher/newsletters/{newsletter}/issues/{id}");
    let cancelled = data(
        &app,
        Method::POST,
        &format!("{issue}/cancel"),
        Some(&ada),
        None,
        200,
    )
    .await;
    assert_eq!(cancelled["status"], "cancelled");
    app.settle_outbox().await;

    let counts = data(
        &app,
        Method::GET,
        &format!("{issue}/delivery"),
        Some(&ada),
        None,
        200,
    )
    .await;
    let count = |end: &str| counts[end].as_u64().unwrap();
    assert_eq!(count("audience"), 6);
    assert_eq!(count("delivered") + count("discarded"), 6, "{counts}");
    // The fan-out records all six long before the third could go out.
    assert!(count("discarded") >= 3, "{counts}");
    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT outcome_reason FROM outbox_messages WHERE status = 'discarded'",
    )
    .fetch_all(&app.get_test_db().pool())
    .await
    .unwrap();
    assert_eq!(reasons, vec!["issue cancelled".to_string()]);
}

#[tokio::test]
async fn re_driving_a_dead_blast_reaches_only_those_still_subscribed() {
    // Each of the three Issue Emails is rejected once, so the blast ends Dead at once.
    let app = spawn_app().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .and(body_string_contains("Lost news"))
        .respond_with(ResponseTemplate::new(422))
        .up_to_n_times(3)
        .with_priority(1)
        .mount(app.email_server())
        .await;
    let readers = readers(3);
    let (_, newsletter, issue) = send_to_readers(&app, &readers, "Lost news").await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while issue_emails(&app, "dead").await < 3 {
        assert!(Instant::now() < deadline, "the blast did not end Dead");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // One reader leaves before the re-drive.
    let left: Uuid = sqlx::query_scalar(
        "SELECT s.id FROM subscriptions s JOIN subscribers r ON r.id = s.subscriber_id \
         WHERE r.email = $1",
    )
    .bind(&readers[0])
    .fetch_one(&app.get_test_db().pool())
    .await
    .unwrap();
    let unsubscribed = status(
        &app,
        Method::POST,
        "/subscriptions/unsubscribe",
        None,
        Some(json!({"token": app.unsubscribe_token(left)})),
    )
    .await;
    assert_eq!(unsubscribed, 200);

    let admin = login(&app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    let outcome = data(
        &app,
        Method::POST,
        "/admin/outbox/dead/redrive",
        Some(&admin),
        Some(json!({"issue_id": issue})),
        200,
    )
    .await;

    assert_eq!(
        outcome,
        json!({"redriven": 3, "held_back": 0, "more": false})
    );
    app.settle_outbox().await;
    assert_eq!(issue_emails(&app, "delivered").await, 2);
    assert_eq!(issue_emails(&app, "discarded").await, 1);
    let counts = data(
        &app,
        Method::GET,
        &format!("/admin/newsletters/{newsletter}/issues/{issue}/delivery"),
        Some(&admin),
        None,
        200,
    )
    .await;
    assert_eq!(
        counts,
        json!({"audience": 3, "pending": 0, "delivered": 2, "discarded": 1, "dead": 0})
    );
}
