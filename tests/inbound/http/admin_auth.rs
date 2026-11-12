//! End to end: the command line creates the first Owner, the Owner invites an Admin over HTTP,
//! and the Admin accepts and logs in, all against a real Postgres. Invite Tokens are read from
//! the Invite emails the stand-in for Resend received. Status-code mapping and request validation
//! are covered by the handlers' in-process tests.

use crate::conf::test_app::{TestApp, spawn_app};
use jarida_lib::app::cli;
use reqwest::{Client, Response};
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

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
