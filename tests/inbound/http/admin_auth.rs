//! End to end: the command line creates the first Owner, the Owner invites an Admin over HTTP,
//! and the Admin accepts and logs in, all against a real Postgres. Invite Tokens are read from
//! the Invite emails the stand-in for Resend received. Status-code mapping and request validation
//! are covered by the handlers' in-process tests.

use crate::conf::test_app::{TestApp, spawn_app};
use jarida_lib::app::cli;
use reqwest::{Client, Response};
use serde_json::{Value, json};
use sqlx::Row;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

const OWNER_EMAIL: &str = "owner@example.com";
const OWNER_PASSWORD: &str = "correct horse battery";
const ADMIN_EMAIL: &str = "admin@example.com";
const ADMIN_PASSWORD: &str = "staple paper clip tray";
const OS_USER: &str = "ops";

/// The tokens a login or refresh returns.
struct Tokens {
    access: String,
    refresh: String,
}

/// An Owner made with the command line, and an Admin the Owner invited, both logged in.
struct OwnerAndAdmin {
    owner: Tokens,
    admin: Tokens,
    admin_id: String,
}

fn url(app: &TestApp, path: &str) -> String {
    format!("{}/api/v1{path}", app.get_address())
}

async fn post_json(app: &TestApp, path: &str, bearer: Option<&str>, body: Value) -> Response {
    let mut request = Client::new().post(url(app, path)).json(&body);
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    request.send().await.expect("Failed to execute request.")
}

async fn get(app: &TestApp, path: &str, bearer: &str) -> Response {
    Client::new()
        .get(url(app, path))
        .bearer_auth(bearer)
        .send()
        .await
        .expect("Failed to execute request.")
}

async fn delete(app: &TestApp, path: &str, bearer: &str) -> Response {
    Client::new()
        .delete(url(app, path))
        .bearer_auth(bearer)
        .send()
        .await
        .expect("Failed to execute request.")
}

/// Reads the tokens out of a login or refresh response, which carries them in the `data`
/// envelope.
async fn tokens_from(response: Response) -> Tokens {
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = response.json().await.expect("The response is not JSON.");
    assert_eq!(body["data"]["token_type"], "Bearer");
    Tokens {
        access: body["data"]["access_token"]
            .as_str()
            .expect("no data.access_token")
            .to_string(),
        refresh: body["data"]["refresh_token"]
            .as_str()
            .expect("no data.refresh_token")
            .to_string(),
    }
}

async fn try_login(app: &TestApp, email: &str, password: &str) -> Response {
    post_json(
        app,
        "/auth/login",
        None,
        json!({"email": email, "password": password}),
    )
    .await
}

async fn login(app: &TestApp, email: &str, password: &str) -> Tokens {
    tokens_from(try_login(app, email, password).await).await
}

async fn refresh(app: &TestApp, refresh_token: &str) -> Response {
    post_json(
        app,
        "/auth/refresh",
        None,
        json!({"refresh_token": refresh_token}),
    )
    .await
}

async fn create_owner(app: &TestApp) {
    cli::create_owner(app.configuration(), OWNER_EMAIL, OWNER_PASSWORD, OS_USER)
        .await
        .expect("Failed to create the owner.");
}

/// Invites `email` as the Owner and returns the new Account's id.
async fn invite(app: &TestApp, owner_access: &str, email: &str) -> String {
    let response = post_json(
        app,
        "/admin/accounts",
        Some(owner_access),
        json!({"email": email}),
    )
    .await;
    assert_eq!(response.status().as_u16(), 201);
    let body: Value = response.json().await.expect("The response is not JSON.");
    body["data"]["id"].as_str().expect("no data.id").to_string()
}

async fn accept(app: &TestApp, token: &str, password: &str) {
    let response = post_json(
        app,
        "/auth/invites/accept",
        None,
        json!({"token": token, "password": password}),
    )
    .await;
    assert_eq!(response.status().as_u16(), 204);
}

/// The command line creates the Owner, who invites the Admin; the Admin accepts and logs in.
async fn owner_invites_admin(app: &TestApp) -> OwnerAndAdmin {
    create_owner(app).await;
    let owner = login(app, OWNER_EMAIL, OWNER_PASSWORD).await;

    let admin_id = invite(app, &owner.access, ADMIN_EMAIL).await;
    let token = app.invite_tokens().await[0].clone();
    accept(app, &token, ADMIN_PASSWORD).await;
    let admin = login(app, ADMIN_EMAIL, ADMIN_PASSWORD).await;

    OwnerAndAdmin {
        owner,
        admin,
        admin_id,
    }
}

async fn unmatched_changes(app: &TestApp) -> Vec<sqlx::postgres::PgRow> {
    sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&app.get_test_db().pool())
        .await
        .expect("Failed to run the detection query.")
}

#[tokio::test]
async fn the_owner_invites_an_admin_who_logs_in_but_cannot_manage_admins() {
    let app = spawn_app().await;

    let OwnerAndAdmin { admin, .. } = owner_invites_admin(&app).await;

    let me = get(&app, "/admin/me", &admin.access).await;
    assert_eq!(me.status().as_u16(), 200);
    let body: Value = me.json().await.expect("The response is not JSON.");
    assert_eq!(body["data"]["role"], "admin");
    assert_eq!(body["data"]["email"], ADMIN_EMAIL);

    let accounts = get(&app, "/admin/accounts", &admin.access).await;
    assert_eq!(accounts.status().as_u16(), 403);
}

#[tokio::test]
async fn a_removed_admin_is_locked_out_at_once() {
    let app = spawn_app().await;
    let OwnerAndAdmin {
        owner,
        admin,
        admin_id,
    } = owner_invites_admin(&app).await;

    let removed = delete(&app, &format!("/admin/accounts/{admin_id}"), &owner.access).await;
    assert_eq!(removed.status().as_u16(), 204);

    assert_eq!(
        get(&app, "/admin/me", &admin.access)
            .await
            .status()
            .as_u16(),
        401
    );
    assert_eq!(refresh(&app, &admin.refresh).await.status().as_u16(), 401);
}

#[tokio::test]
async fn nothing_the_api_does_is_reported_as_out_of_band() {
    let app = spawn_app().await;
    let OwnerAndAdmin {
        owner,
        admin,
        admin_id,
    } = owner_invites_admin(&app).await;
    assert_eq!(
        get(&app, "/admin/me", &admin.access)
            .await
            .status()
            .as_u16(),
        200
    );
    let refreshed = tokens_from(refresh(&app, &admin.refresh).await).await;

    // An Invite resent and then revoked, for a second invitee.
    let invitee_id = invite(&app, &owner.access, "invitee@example.com").await;
    let resent = post_json(
        &app,
        &format!("/admin/accounts/{invitee_id}/invite"),
        Some(&owner.access),
        json!({}),
    )
    .await;
    assert_eq!(resent.status().as_u16(), 204);
    let revoked = delete(
        &app,
        &format!("/admin/accounts/{invitee_id}/invite"),
        &owner.access,
    )
    .await;
    assert_eq!(revoked.status().as_u16(), 204);

    let removed = delete(&app, &format!("/admin/accounts/{admin_id}"), &owner.access).await;
    assert_eq!(removed.status().as_u16(), 204);
    assert_eq!(
        refresh(&app, &refreshed.refresh).await.status().as_u16(),
        401
    );

    cli::reset_password(
        app.configuration(),
        OWNER_EMAIL,
        "a brand new passphrase",
        OS_USER,
    )
    .await
    .expect("Failed to reset the password.");
    let logout = post_json(
        &app,
        "/auth/logout",
        None,
        json!({"refresh_token": owner.refresh}),
    )
    .await;
    assert_eq!(logout.status().as_u16(), 204);

    let rows = unmatched_changes(&app).await;
    let reported: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row.get("table_name"), row.get("operation")))
        .collect();
    assert!(reported.is_empty(), "reported as out of band: {reported:?}");
}

#[tokio::test]
async fn a_change_made_with_sql_is_reported() {
    let app = spawn_app().await;
    let OwnerAndAdmin { admin_id, .. } = owner_invites_admin(&app).await;
    let admin_uuid = Uuid::parse_str(&admin_id).expect("The account id is not a UUID.");

    sqlx::query("UPDATE accounts SET role = 'owner' WHERE id = $1")
        .bind(admin_uuid)
        .execute(&app.get_test_db().pool())
        .await
        .expect("Failed to update the account.");

    let rows = unmatched_changes(&app).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("table_name"), "accounts");
    assert_eq!(rows[0].get::<String, _>("operation"), "UPDATE");
    assert_eq!(rows[0].get::<String, _>("row_id"), admin_id);
    assert_eq!(rows[0].get::<String, _>("db_user"), "postgres");
}

#[tokio::test]
async fn reset_password_ends_existing_sessions() {
    let app = spawn_app().await;
    create_owner(&app).await;
    let before = login(&app, OWNER_EMAIL, OWNER_PASSWORD).await;

    let new_password = "a brand new passphrase";
    cli::reset_password(app.configuration(), OWNER_EMAIL, new_password, OS_USER)
        .await
        .expect("Failed to reset the password.");

    assert_eq!(refresh(&app, &before.refresh).await.status().as_u16(), 401);
    assert_eq!(
        get(&app, "/admin/me", &before.access)
            .await
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        try_login(&app, OWNER_EMAIL, OWNER_PASSWORD)
            .await
            .status()
            .as_u16(),
        401
    );
    login(&app, OWNER_EMAIL, new_password).await;
}

#[tokio::test]
async fn the_command_line_says_why_it_refused() {
    let app = spawn_app().await;
    create_owner(&app).await;

    let again = cli::create_owner(app.configuration(), OWNER_EMAIL, OWNER_PASSWORD, OS_USER)
        .await
        .expect_err("a second owner with the same email was created");
    assert_eq!(
        again.to_string(),
        "an account with this email already exists"
    );

    let unknown = cli::reset_password(
        app.configuration(),
        "nobody@example.com",
        OWNER_PASSWORD,
        OS_USER,
    )
    .await
    .expect_err("reset the password of an unknown account");
    assert_eq!(unknown.to_string(), "no active account with this email");
}

/// Invites `ADMIN_EMAIL` as a freshly made Owner and returns the Owner's access token.
async fn owner_access(app: &TestApp) -> String {
    create_owner(app).await;
    login(app, OWNER_EMAIL, OWNER_PASSWORD).await.access
}

/// The Resend stand-in answers 503 to every send. Inviting is still accepted, and the owed
/// Invite stays pending for the relay to retry.
#[tokio::test]
async fn invite_succeeds_while_resend_answers_503() {
    let app = spawn_app().await;
    let owner = owner_access(&app).await;
    app.email_server().reset().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .respond_with(ResponseTemplate::new(503))
        .mount(app.email_server())
        .await;
    let pool = app.get_test_db().pool();

    invite(&app, &owner, ADMIN_EMAIL).await;

    // Wait for the whole 503 round trip: Resend was asked, the attempt failed, and the relay
    // released the row with its next attempt in the future.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let posts = app
            .email_server()
            .received_requests()
            .await
            .expect("Request recording is disabled on the email server.")
            .iter()
            .filter(|request| request.url.path() == "/emails")
            .count();
        let row = sqlx::query(
            "SELECT status, attempts, claim_id IS NULL AS unclaimed, \
             locked_until IS NULL AS unlocked, available_at > now() AS later, \
             last_error IS NOT NULL AS failed \
             FROM outbox_messages WHERE kind = 'admin_invite'",
        )
        .fetch_one(&pool)
        .await
        .expect("Failed to read the outbox row.");
        let status: String = row.get("status");
        let attempts: i32 = row.get("attempts");
        let retry_scheduled = row.get::<bool, _>("unclaimed")
            && row.get::<bool, _>("unlocked")
            && row.get::<bool, _>("later")
            && row.get::<bool, _>("failed");
        if posts >= 1 && status == "pending" && attempts >= 1 && retry_scheduled {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the 503 round trip never finished: {posts} posts, {status} after {attempts} attempts"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // The Account and its Invite are stored whatever Resend does.
    let invited: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invites i JOIN accounts a ON a.id = i.account_id WHERE a.status = 'invited'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(invited, 1);
}

/// End to end through the relay: the email the relay sends carries a link that accepts the
/// Invite, the Invite's row id is the message id Resend got as its idempotency key, and the
/// accepted Admin logs in.
#[tokio::test]
async fn the_invite_link_accepts_the_invite() {
    let app = spawn_app().await;
    let owner = owner_access(&app).await;
    let admin_id = invite(&app, &owner, ADMIN_EMAIL).await;

    let tokens = app.invite_tokens().await;
    assert_eq!(tokens.len(), 1);
    accept(&app, &tokens[0], ADMIN_PASSWORD).await;

    let admin = login(&app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    let me = get(&app, "/admin/me", &admin.access).await;
    assert_eq!(me.status().as_u16(), 200);
    let pool = app.get_test_db().pool();
    let (invite_id, status): (Uuid, String) = sqlx::query_as(
        "SELECT i.id, m.status FROM invites i JOIN outbox_messages m ON m.id = i.id \
         WHERE i.account_id = $1",
    )
    .bind(Uuid::parse_str(&admin_id).unwrap())
    .fetch_one(&pool)
    .await
    .expect("The Invite has no outbox message of its id.");
    assert_eq!(status, "delivered");
    let keys: Vec<String> = app
        .email_server()
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/emails")
        .map(|request| {
            request
                .headers
                .get("Idempotency-Key")
                .expect("The email has no Idempotency-Key.")
                .to_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(keys, vec![invite_id.to_string()]);
}

/// The Invite Token is derived at send time and only emailed: it is in no column of the outbox,
/// the Invites or the Change Records, however the rows are read.
#[tokio::test]
async fn no_invite_token_is_stored_anywhere() {
    let app = spawn_app().await;
    let owner = owner_access(&app).await;
    invite(&app, &owner, ADMIN_EMAIL).await;
    let token = app.invite_tokens().await[0].clone();
    let pool = app.get_test_db().pool();

    // Every column of a row, as text, which covers text and jsonb columns alike.
    for (table, query) in [
        ("outbox_messages", "SELECT t::text FROM outbox_messages t"),
        ("invites", "SELECT t::text FROM invites t"),
        ("change_records", "SELECT t::text FROM change_records t"),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query).fetch_all(&pool).await.unwrap();
        assert!(!rows.is_empty(), "{table} has no rows to check");
        for row in rows {
            assert!(
                !row.contains(&token),
                "the invite token is in {table}: {row}"
            );
        }
    }
}
