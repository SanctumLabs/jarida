//! The Postgres adapter for the access datastore port, run as the runtime role `jarida_app`.
//! Rows are read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use crate::conf::test_invites::invite_message;
use chrono::{SubsecRound, TimeDelta, Utc};
use claims::{assert_matches, assert_ok};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::entities::id::SessionId;
use jarida_lib::domain::access::ports::access_datastore::{
    AcceptInviteStoreError, AccessDatastorePort, InsertOwnerError, InviteState,
    RemoveAccountStoreError, RotateOutcome, SaveInviteError, StartSessionError,
};
use jarida_lib::domain::access::values::{
    AccountStatus, InviteToken, PasswordHash, RefreshToken, Role,
};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::outbox::values::enums::MessageStatus;
use jarida_lib::domain::outbox::values::ids::OutboxMessageId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::access_datastore::AccessDatastore;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

const OS_USER: &str = "ops";

fn store(db: &TestDb) -> AccessDatastore {
    AccessDatastore::new(PostgresClient::new(&db.db_settings()).expect("Failed to build a client"))
}

fn email(raw: &str) -> EmailAddress {
    EmailAddress::new(raw).unwrap()
}

fn hash(label: &str) -> PasswordHash {
    PasswordHash::new(format!("$argon2id$v=19$m=65536,t=3,p=4$c2FsdA${label}"))
}

fn cli() -> Actor {
    Actor::Cli {
        os_user: OS_USER.to_string(),
    }
}

fn event(actor: Actor, action: AuditAction, account: &Account) -> AuditEvent {
    AuditEvent::now(actor, action, Resource::account(&account.id()))
}

async fn insert_owner(store: &AccessDatastore, raw_email: &str) -> Account {
    let owner = Account::owner(email(raw_email));
    store
        .insert_owner(
            &owner,
            &hash("owner"),
            &event(cli(), AuditAction::OwnerCreated, &owner),
        )
        .await
        .expect("Failed to insert an owner");
    owner
}

/// Invites a new Admin on behalf of `owner`, returning the Account and its Invite Token.
async fn invite(
    store: &AccessDatastore,
    owner: &Account,
    raw_email: &str,
) -> (Account, InviteToken) {
    let (admin, token, _) = invite_with_message_id(store, owner, raw_email).await;
    (admin, token)
}

/// [`invite`], also returning the id of the outbox message the Invite was stored with, which is
/// the Invite's row id.
async fn invite_with_message_id(
    store: &AccessDatastore,
    owner: &Account,
    raw_email: &str,
) -> (Account, InviteToken, OutboxMessageId) {
    let admin = Account::invited_admin(email(raw_email));
    let (message, token) = invite_message(admin.id());
    store
        .save_invite(
            &admin,
            None,
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountInvited,
                &admin,
            ),
            &message,
        )
        .await
        .expect("Failed to save an invite");
    (admin, token, message.id())
}

/// Accepts the Invite named by `token`, returning the now Active Account.
async fn accept(store: &AccessDatastore, token: &InviteToken) -> Account {
    let (invite, mut account) = store
        .find_usable_invite(token, Utc::now())
        .await
        .unwrap()
        .expect("the invite should be usable");
    account.activate().unwrap();
    store
        .accept_invite(
            invite,
            &account,
            &hash("admin"),
            &event(
                Actor::Account(account.id()),
                AuditAction::AccountActivated,
                &account,
            ),
        )
        .await
        .expect("Failed to accept the invite");
    account
}

/// Starts a Session for `account` as a login that verified `hash` would.
async fn try_start_session(
    store: &AccessDatastore,
    account: &Account,
    verified: &PasswordHash,
) -> Result<(SessionId, RefreshToken), StartSessionError> {
    let session_id = SessionId::new();
    let token = RefreshToken::generate();
    store
        .start_session(
            &account.id(),
            verified,
            &session_id,
            &token,
            Utc::now() + TimeDelta::days(7),
            &AuditEvent::now(
                Actor::Account(account.id()),
                AuditAction::SessionStarted,
                Resource::session(&session_id.as_uuid()),
            ),
        )
        .await?;
    Ok((session_id, token))
}

/// Starts a Session for `account`, which has a password, as a login with that password would.
async fn start_session(store: &AccessDatastore, account: &Account) -> (SessionId, RefreshToken) {
    let hash = store
        .find_password_hash(&account.id())
        .await
        .unwrap()
        .expect("the account should have a password");
    try_start_session(store, account, &hash)
        .await
        .expect("Failed to start a session")
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn status_of(pool: &PgPool, account: &Account) -> String {
    sqlx::query_scalar("SELECT status FROM accounts WHERE id = $1")
        .bind(account.id().as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_owner_and_their_audit_event_commit_together() {
    let db = spawn_db().await;
    let owner = insert_owner(&store(&db), "ursula@example.com").await;

    let account = sqlx::query("SELECT email, role, status FROM accounts WHERE id = $1")
        .bind(owner.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(account.get::<String, _>("email"), "ursula@example.com");
    assert_eq!(account.get::<String, _>("role"), "owner");
    assert_eq!(account.get::<String, _>("status"), "active");

    let hash: String =
        sqlx::query_scalar("SELECT password_hash FROM credentials WHERE account_id = $1")
            .bind(owner.id().as_uuid())
            .fetch_one(&db.pool())
            .await
            .unwrap();
    assert_eq!(hash, self::hash("owner").as_ref());

    let audit = sqlx::query(
        "SELECT actor_kind, actor_account_id, actor_detail, action, resource_type, resource_id,
                details, transaction_id::text AS transaction_id
         FROM audit_events",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(audit.len(), 1);
    let audit = &audit[0];
    assert_eq!(audit.get::<String, _>("actor_kind"), "cli");
    assert_eq!(audit.get::<Option<Uuid>, _>("actor_account_id"), None);
    assert_eq!(
        audit.get::<Option<String>, _>("actor_detail").as_deref(),
        Some(OS_USER)
    );
    assert_eq!(audit.get::<String, _>("action"), "account.owner_created");
    assert_eq!(audit.get::<String, _>("resource_type"), "account");
    assert_eq!(
        audit.get::<String, _>("resource_id"),
        owner.id().as_uuid().to_string()
    );

    // The Change Records of the owner's rows were written in the Audit Event's transaction.
    let transactions: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT transaction_id::text FROM change_records")
            .fetch_all(&db.pool())
            .await
            .unwrap();
    assert_eq!(transactions, [audit.get::<String, _>("transaction_id")]);
}

#[tokio::test]
async fn audit_event_details_and_account_actors_are_stored() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (session_id, _) = start_session(&store, &owner).await;

    store
        .revoke_session(
            &session_id,
            &AuditEvent::now(
                Actor::Account(owner.id()),
                AuditAction::SessionRevoked,
                Resource::session(&session_id.as_uuid()),
            )
            .with_detail("reason", "refresh_token_reuse"),
        )
        .await
        .unwrap();

    let row = sqlx::query(
        "SELECT actor_kind, actor_account_id, actor_detail, resource_type, resource_id,
                details::text AS details
         FROM audit_events WHERE action = 'session.revoked'",
    )
    .fetch_one(&db.pool())
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("actor_kind"), "account");
    assert_eq!(
        row.get::<Option<Uuid>, _>("actor_account_id"),
        Some(owner.id().as_uuid())
    );
    assert_eq!(row.get::<Option<String>, _>("actor_detail"), None);
    assert_eq!(row.get::<String, _>("resource_type"), "session");
    assert_eq!(
        row.get::<String, _>("resource_id"),
        session_id.as_uuid().to_string()
    );
    assert_eq!(
        row.get::<String, _>("details"),
        r#"{"reason": "refresh_token_reuse"}"#
    );
}

#[tokio::test]
async fn a_failed_write_leaves_no_audit_event() {
    let db = spawn_db().await;
    let store = store(&db);
    insert_owner(&store, "ursula@example.com").await;

    let second = Account::owner(email("ursula@example.com"));
    let result = store
        .insert_owner(
            &second,
            &hash("second"),
            &event(cli(), AuditAction::OwnerCreated, &second),
        )
        .await;

    assert_matches!(result, Err(InsertOwnerError::EmailTaken));
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        1
    );
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM accounts").await, 1);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM credentials").await,
        1
    );
}

#[tokio::test]
async fn email_lookup_ignores_case() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "Ursula@Example.com").await;

    let found = store
        .find_account_by_email(&email("ursula@example.com"))
        .await
        .unwrap();
    assert_eq!(found, Some(owner));

    let other = Account::owner(email("URSULA@example.com"));
    let result = store
        .insert_owner(
            &other,
            &hash("other"),
            &event(cli(), AuditAction::OwnerCreated, &other),
        )
        .await;
    assert_matches!(result, Err(InsertOwnerError::EmailTaken));
}

#[tokio::test]
async fn login_failures_match_regardless_of_case() {
    let db = spawn_db().await;
    let store = store(&db);
    let now = Utc::now();
    let long_ago = now - TimeDelta::hours(2);

    store
        .record_login_attempt(&email("Ada@Example.com"), long_ago, long_ago)
        .await
        .unwrap();
    for (raw, succeeded, minutes) in [
        ("ADA@example.com", false, 3),
        ("ada@example.com", true, 2),
        ("ada@EXAMPLE.com", false, 1),
        ("bob@example.com", false, 1),
    ] {
        let attempt = store
            .record_login_attempt(
                &email(raw),
                now - TimeDelta::minutes(minutes),
                now - TimeDelta::minutes(15),
            )
            .await
            .unwrap();
        if succeeded {
            // Run as the runtime role, which may change only whether an attempt succeeded.
            store.mark_login_attempt_succeeded(&attempt).await.unwrap();
        }
    }

    let failures = store
        .find_login_failures(&email("ada@example.com"), now - TimeDelta::minutes(15))
        .await
        .unwrap();
    assert_eq!(
        failures,
        [now - TimeDelta::minutes(3), now - TimeDelta::minutes(1)].map(|t| t.trunc_subsecs(6))
    );
    // The attempt before the period was pruned.
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM login_attempts").await,
        4
    );
}

#[tokio::test]
async fn tokens_are_stored_hashed() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (_, invite_token) = invite(&store, &owner, "ada@example.com").await;
    let (_, refresh_token) = start_session(&store, &owner).await;

    for (table, raw) in [
        ("invites", invite_token.as_ref()),
        ("refresh_tokens", refresh_token.as_ref()),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT to_jsonb(t)::text FROM {table} t"
        )))
        .fetch_all(&db.pool())
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "{table}");
        assert!(!rows[0].contains(raw), "{table} stores the raw token");

        let digest_matches: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT token_hash = encode(sha256(convert_to($1, 'UTF8')), 'hex') FROM {table}"
        )))
        .bind(raw)
        .fetch_one(&db.pool())
        .await
        .unwrap();
        assert!(
            digest_matches,
            "{table} token_hash is not the SHA-256 hex digest"
        );
    }

    // And the stored tokens are found by the raw token.
    assert!(
        store
            .find_usable_invite(&invite_token, Utc::now())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .find_refresh_token(&refresh_token)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn change_records_exclude_secrets() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    invite(&store, &owner, "ada@example.com").await;

    let rows = sqlx::query(
        "SELECT table_name, new_row::text AS new_row, app_actor, new_row ? 'password_hash' AS has_hash,
                new_row ? 'token_hash' AS has_token
         FROM change_records WHERE operation = 'INSERT' ORDER BY id",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    let by_table = |table: &str| {
        rows.iter()
            .find(|r| r.get::<String, _>("table_name") == table)
            .unwrap_or_else(|| panic!("no change record for {table}"))
    };

    let owner_actor = format!("cli:{OS_USER}");
    let accounts = by_table("accounts");
    assert_eq!(
        accounts.get::<Option<String>, _>("app_actor"),
        Some(owner_actor.clone())
    );

    let credentials = by_table("credentials");
    assert!(!credentials.get::<bool, _>("has_hash"));
    assert!(
        credentials
            .get::<String, _>("new_row")
            .contains(r#""kind": "password""#)
    );
    assert_eq!(
        credentials.get::<Option<String>, _>("app_actor"),
        Some(owner_actor)
    );

    let invites = by_table("invites");
    assert!(!invites.get::<bool, _>("has_token"));
    assert!(
        invites
            .get::<String, _>("new_row")
            .contains(&owner.id().as_uuid().to_string())
    );
    assert_eq!(
        invites.get::<Option<String>, _>("app_actor"),
        Some(format!("account:{}", owner.id().as_uuid()))
    );
}

#[tokio::test]
async fn writes_through_the_datastore_are_never_unmatched() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (_, token) = invite(&store, &owner, "ada@example.com").await;
    let mut admin = accept(&store, &token).await;
    start_session(&store, &admin).await;

    store
        .set_password(
            &admin.id(),
            &hash("new"),
            &event(cli(), AuditAction::PasswordReset, &admin),
        )
        .await
        .unwrap();
    let (invited, _) = invite(&store, &owner, "bob@example.com").await;
    store
        .revoke_invites(
            &invited.id(),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteRevoked,
                &invited,
            ),
        )
        .await
        .unwrap();
    admin.remove();
    store
        .remove_account(
            &admin,
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountRemoved,
                &admin,
            ),
        )
        .await
        .unwrap();

    assert!(count(&db.pool(), "SELECT count(*) FROM change_records").await > 0);
    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(&db.pool())
        .await
        .unwrap();
    assert!(
        unmatched.is_empty(),
        "{} unmatched change records",
        unmatched.len()
    );
}

#[tokio::test]
async fn rotation_is_atomic() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (session_id, old) = start_session(&store, &owner).await;

    let expires_at = Utc::now() + TimeDelta::days(7);
    let (first, second) = (RefreshToken::generate(), RefreshToken::generate());
    let (a, b) = (store.clone(), store.clone());
    let (one, two) = tokio::join!(
        a.rotate_refresh_token(&old, &first, expires_at),
        b.rotate_refresh_token(&old, &second, expires_at),
    );

    let mut outcomes = [one.unwrap(), two.unwrap()];
    outcomes.sort_by_key(|o| *o == RotateOutcome::NotCurrent);
    assert_eq!(
        outcomes,
        [RotateOutcome::Rotated, RotateOutcome::NotCurrent]
    );

    let stored_old = store.find_refresh_token(&old).await.unwrap().unwrap();
    assert!(stored_old.replaced);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM refresh_tokens").await,
        2
    );
    let winners = [&first, &second].map(|t| {
        let store = store.clone();
        let t = t.clone();
        async move { store.find_refresh_token(&t).await.unwrap() }
    });
    let [w1, w2] = winners;
    let (w1, w2) = tokio::join!(w1, w2);
    let current = w1.or(w2).expect("the winning token should be stored");
    assert_eq!(current.session_id, session_id);
    assert_eq!(current.account_id, owner.id());
    assert!(!current.replaced && !current.revoked);
}

#[tokio::test]
async fn revoking_a_session_revokes_its_tokens() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (session_id, token) = start_session(&store, &owner).await;

    assert_eq!(
        store.find_live_session_account(&session_id).await.unwrap(),
        Some(owner.clone())
    );
    store
        .revoke_session(
            &session_id,
            &AuditEvent::now(
                Actor::Account(owner.id()),
                AuditAction::SessionEnded,
                Resource::session(&session_id.as_uuid()),
            ),
        )
        .await
        .unwrap();

    assert_eq!(
        store.find_live_session_account(&session_id).await.unwrap(),
        None
    );
    assert!(
        store
            .find_refresh_token(&token)
            .await
            .unwrap()
            .unwrap()
            .revoked
    );
    let next = RefreshToken::generate();
    let outcome = store
        .rotate_refresh_token(&token, &next, Utc::now() + TimeDelta::days(7))
        .await
        .unwrap();
    assert_eq!(outcome, RotateOutcome::NotCurrent);
}

#[tokio::test]
async fn setting_a_password_replaces_it_and_ends_every_session() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (first, _) = start_session(&store, &owner).await;
    let (second, _) = start_session(&store, &owner).await;

    store
        .set_password(
            &owner.id(),
            &hash("reset"),
            &event(cli(), AuditAction::PasswordReset, &owner),
        )
        .await
        .unwrap();

    assert_eq!(
        store.find_password_hash(&owner.id()).await.unwrap(),
        Some(hash("reset"))
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM credentials").await,
        1
    );
    for session in [first, second] {
        assert_eq!(
            store.find_live_session_account(&session).await.unwrap(),
            None
        );
    }
}

#[tokio::test]
async fn removing_the_last_active_owner_is_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let first = insert_owner(&store, "ursula@example.com").await;
    let remove = |owner: &Account| {
        let mut removed = owner.clone();
        removed.remove();
        let event = event(
            Actor::Account(owner.id()),
            AuditAction::AccountRemoved,
            owner,
        );
        let store = store.clone();
        async move { store.remove_account(&removed, &event).await }
    };

    assert_matches!(
        remove(&first).await,
        Err(RemoveAccountStoreError::LastOwner)
    );
    assert_eq!(status_of(&db.pool(), &first).await, "active");
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        1
    );

    let second = insert_owner(&store, "vera@example.com").await;
    let (session_id, _) = start_session(&store, &first).await;
    assert_ok!(remove(&first).await);
    assert_eq!(status_of(&db.pool(), &first).await, "removed");
    assert_eq!(
        store.find_live_session_account(&session_id).await.unwrap(),
        None
    );

    assert_matches!(
        remove(&second).await,
        Err(RemoveAccountStoreError::LastOwner)
    );
    assert_eq!(status_of(&db.pool(), &second).await, "active");
}

#[tokio::test]
async fn removing_an_invited_admin_revokes_their_invite() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (mut admin, token) = invite(&store, &owner, "ada@example.com").await;

    admin.remove();
    store
        .remove_account(
            &admin,
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountRemoved,
                &admin,
            ),
        )
        .await
        .unwrap();

    assert_eq!(status_of(&db.pool(), &admin).await, "removed");
    assert!(
        store
            .find_usable_invite(&token, Utc::now())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn accepting_a_used_invite_is_no_longer_usable() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (_, token) = invite(&store, &owner, "ada@example.com").await;
    let (invite_id, mut account) = store
        .find_usable_invite(&token, Utc::now())
        .await
        .unwrap()
        .unwrap();
    account.activate().unwrap();
    let password = hash("admin");
    let activated = event(
        Actor::Account(account.id()),
        AuditAction::AccountActivated,
        &account,
    );
    let accept = || store.accept_invite(invite_id, &account, &password, &activated);

    assert_ok!(accept().await);
    let events = count(&db.pool(), "SELECT count(*) FROM audit_events").await;
    assert_matches!(accept().await, Err(AcceptInviteStoreError::NoLongerUsable));
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events
    );

    let stored = store.find_account(&account.id()).await.unwrap().unwrap();
    assert_eq!(stored.status(), AccountStatus::Active);
    assert_eq!(stored.role(), Role::Admin);
    assert_eq!(
        store.find_password_hash(&account.id()).await.unwrap(),
        Some(hash("admin"))
    );
    assert!(
        store
            .find_usable_invite(&token, Utc::now())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn accepting_a_revoked_or_expired_invite_is_no_longer_usable() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;

    for expire in [false, true] {
        let raw = if expire {
            "expired@example.com"
        } else {
            "revoked@example.com"
        };
        let (_, token) = invite(&store, &owner, raw).await;
        let (invite_id, mut account) = store
            .find_usable_invite(&token, Utc::now())
            .await
            .unwrap()
            .unwrap();
        if expire {
            sqlx::query(
                "UPDATE invites SET expires_at = now() - interval '1 second' WHERE account_id = $1",
            )
            .bind(account.id().as_uuid())
            .execute(&db.pool())
            .await
            .unwrap();
        } else {
            store
                .revoke_invites(
                    &account.id(),
                    &event(
                        Actor::Account(owner.id()),
                        AuditAction::InviteRevoked,
                        &account,
                    ),
                )
                .await
                .unwrap();
        }
        account.activate().unwrap();

        let result = store
            .accept_invite(
                invite_id,
                &account,
                &hash("admin"),
                &event(
                    Actor::Account(account.id()),
                    AuditAction::AccountActivated,
                    &account,
                ),
            )
            .await;

        assert_matches!(result, Err(AcceptInviteStoreError::NoLongerUsable), "{raw}");
        assert_eq!(status_of(&db.pool(), &account).await, "invited", "{raw}");
        assert_eq!(store.find_password_hash(&account.id()).await.unwrap(), None);
    }
}

#[tokio::test]
async fn a_new_invite_revokes_the_previous_one() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, first) = invite(&store, &owner, "ada@example.com").await;

    let (message, second) = invite_message(admin.id());
    store
        .save_invite(
            &admin,
            Some(AccountStatus::Invited),
            &second,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteResent,
                &admin,
            ),
            &message,
        )
        .await
        .unwrap();

    assert!(
        store
            .find_usable_invite(&first, Utc::now())
            .await
            .unwrap()
            .is_none()
    );
    let (_, found) = store
        .find_usable_invite(&second, Utc::now())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found, admin);
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM accounts").await, 2);
}

#[tokio::test]
async fn a_stale_invite_does_not_move_an_active_account_back_to_invited() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (stale, token) = invite(&store, &owner, "ada@example.com").await;
    // The invitee accepts after the Owner read the Account as Invited to resend the Invite.
    accept(&store, &token).await;
    let events = count(&db.pool(), "SELECT count(*) FROM audit_events").await;
    let invites = count(&db.pool(), "SELECT count(*) FROM invites").await;
    let messages = count(&db.pool(), "SELECT count(*) FROM outbox_messages").await;

    let (message, token) = invite_message(stale.id());
    let result = store
        .save_invite(
            &stale,
            Some(AccountStatus::Invited),
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteResent,
                &stale,
            ),
            &message,
        )
        .await;

    assert_matches!(result, Err(SaveInviteError::StatusChanged));
    assert_eq!(status_of(&db.pool(), &stale).await, "active");
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM invites").await,
        invites
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM outbox_messages").await,
        messages
    );
}

/// A resend that read the Account as Invited, raced by a removal that committed first: storing
/// the stale Invited copy would undo the removal and leave a usable Invite.
#[tokio::test]
async fn a_stale_resend_does_not_undo_a_removal() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (stale, _) = invite(&store, &owner, "ada@example.com").await;
    let mut removed = stale.clone();
    removed.remove();
    store
        .remove_account(
            &removed,
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountRemoved,
                &removed,
            ),
        )
        .await
        .unwrap();
    let events = count(&db.pool(), "SELECT count(*) FROM audit_events").await;
    let invites = count(&db.pool(), "SELECT count(*) FROM invites").await;
    let messages = count(&db.pool(), "SELECT count(*) FROM outbox_messages").await;
    let (message, token) = invite_message(stale.id());

    let result = store
        .save_invite(
            &stale,
            Some(AccountStatus::Invited),
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteResent,
                &stale,
            ),
            &message,
        )
        .await;

    assert_matches!(result, Err(SaveInviteError::StatusChanged));
    assert_eq!(status_of(&db.pool(), &stale).await, "removed");
    assert!(
        store
            .find_usable_invite(&token, Utc::now())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM invites").await,
        invites
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM outbox_messages").await,
        messages
    );
}

#[tokio::test]
async fn accounts_are_listed_and_found_by_id() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, _) = invite(&store, &owner, "ada@example.com").await;

    let mut listed: Vec<_> = store
        .list_accounts()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| listed.account)
        .collect();
    listed.sort_by_key(|a| a.email().to_string());
    assert_eq!(listed, [admin.clone(), owner.clone()]);
    assert_eq!(store.find_account(&admin.id()).await.unwrap(), Some(admin));
    assert_eq!(
        store
            .find_account(&jarida_lib::domain::shared::ids::AccountId::new())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_session_is_not_started_with_a_stale_hash_or_for_a_removed_account() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    // The password was reset after the login read the hash it verified.
    store
        .set_password(
            &owner.id(),
            &hash("reset"),
            &event(cli(), AuditAction::PasswordReset, &owner),
        )
        .await
        .unwrap();
    // The Admin was removed after the login read their hash.
    let (_, token) = invite(&store, &owner, "ada@example.com").await;
    let mut admin = accept(&store, &token).await;
    admin.remove();
    store
        .remove_account(
            &admin,
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountRemoved,
                &admin,
            ),
        )
        .await
        .unwrap();
    let events = count(&db.pool(), "SELECT count(*) FROM audit_events").await;

    for (account, verified) in [(&owner, hash("owner")), (&admin, hash("admin"))] {
        let result = try_start_session(&store, account, &verified).await;

        assert_matches!(
            result,
            Err(StartSessionError::NoLongerValid),
            "{}",
            account.email()
        );
    }
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM sessions").await, 0);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM refresh_tokens").await,
        0
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events
    );
}

#[tokio::test]
async fn accepting_an_invite_revokes_any_session_of_the_account() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, token) = invite(&store, &owner, "ada@example.com").await;
    // A Session left over from before the Account was removed and invited again.
    let leftover = Uuid::new_v4();
    sqlx::query("INSERT INTO sessions (id, account_id) VALUES ($1, $2)")
        .bind(leftover)
        .bind(admin.id().as_uuid())
        .execute(&db.pool())
        .await
        .unwrap();

    accept(&store, &token).await;

    assert_eq!(
        store
            .find_live_session_account(&SessionId::from(leftover))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_session_waits_for_a_concurrent_reset_and_is_then_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    // A password reset in progress: it locked the Account and changed the hash, uncommitted.
    let mut reset = db.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(owner.id().as_uuid())
        .execute(&mut *reset)
        .await
        .unwrap();
    sqlx::query("UPDATE credentials SET password_hash = $2 WHERE account_id = $1")
        .bind(owner.id().as_uuid())
        .bind(hash("reset").as_ref())
        .execute(&mut *reset)
        .await
        .unwrap();

    // A login that verified the old password.
    let login = {
        let (store, owner) = (store.clone(), owner.clone());
        tokio::spawn(async move { try_start_session(&store, &owner, &hash("owner")).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!login.is_finished(), "the login should wait for the reset");
    reset.commit().await.unwrap();

    assert_matches!(login.await.unwrap(), Err(StartSessionError::NoLongerValid));
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM sessions").await, 0);
}

#[tokio::test]
async fn a_reset_or_removal_waits_for_a_starting_session_and_then_revokes_it() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (_, token) = invite(&store, &owner, "ada@example.com").await;
    let admin = accept(&store, &token).await;

    for remove in [false, true] {
        // A Session being started: the Account and Credential are locked as start_session
        // locks them, and the Session is stored, uncommitted.
        let mut login = db.pool().begin().await.unwrap();
        sqlx::query(
            "SELECT a.id FROM accounts a JOIN credentials c ON c.account_id = a.id
             WHERE a.id = $1 FOR SHARE OF a, c",
        )
        .bind(admin.id().as_uuid())
        .execute(&mut *login)
        .await
        .unwrap();
        let session_id = Uuid::new_v4();
        sqlx::query("INSERT INTO sessions (id, account_id) VALUES ($1, $2)")
            .bind(session_id)
            .bind(admin.id().as_uuid())
            .execute(&mut *login)
            .await
            .unwrap();

        let write = {
            let (store, owner, mut admin) = (store.clone(), owner.clone(), admin.clone());
            tokio::spawn(async move {
                if remove {
                    admin.remove();
                    let removed = event(
                        Actor::Account(owner.id()),
                        AuditAction::AccountRemoved,
                        &admin,
                    );
                    store.remove_account(&admin, &removed).await.unwrap();
                } else {
                    let reset = event(cli(), AuditAction::PasswordReset, &admin);
                    store
                        .set_password(&admin.id(), &hash("reset"), &reset)
                        .await
                        .unwrap();
                }
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!write.is_finished(), "remove = {remove}: should wait");
        login.commit().await.unwrap();
        write.await.unwrap();

        assert_eq!(
            store
                .find_live_session_account(&SessionId::from(session_id))
                .await
                .unwrap(),
            None,
            "remove = {remove}"
        );
    }
}

#[tokio::test]
async fn a_second_first_invite_of_the_same_email_is_email_taken() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    invite(&store, &owner, "ada@example.com").await;
    let events = count(&db.pool(), "SELECT count(*) FROM audit_events").await;
    let messages = count(&db.pool(), "SELECT count(*) FROM outbox_messages").await;

    // A concurrent first Invite of the same email, with its own new Account, saves second.
    let second = Account::invited_admin(email("Ada@Example.com"));
    let (message, token) = invite_message(second.id());
    let result = store
        .save_invite(
            &second,
            None,
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::AccountInvited,
                &second,
            ),
            &message,
        )
        .await;

    assert_matches!(result, Err(SaveInviteError::EmailTaken));
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM outbox_messages").await,
        messages
    );
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM accounts").await, 2);
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM invites").await, 1);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events
    );
}

/// An Invite is stored under the id of the outbox message that owes its email, in the same
/// transaction, and the message names the Account it is about.
#[tokio::test]
async fn an_invite_is_stored_under_its_outbox_message_id() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;

    let (admin, _, message_id) = invite_with_message_id(&store, &owner, "ada@example.com").await;

    let invite_id: Uuid = sqlx::query_scalar("SELECT id FROM invites WHERE account_id = $1")
        .bind(admin.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(invite_id, message_id.as_uuid());
    let row = sqlx::query("SELECT kind, subject_id, status FROM outbox_messages WHERE id = $1")
        .bind(message_id.as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("kind"), "admin_invite");
    assert_eq!(row.get::<Uuid, _>("subject_id"), admin.id().as_uuid());
    assert_eq!(row.get::<String, _>("status"), "pending");
}

#[tokio::test]
async fn an_invite_for_delivery_reports_its_email_state_and_digest_match() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, token, message_id) =
        invite_with_message_id(&store, &owner, "ada@example.com").await;
    let id = message_id.as_uuid();

    let found = store
        .find_invite_for_delivery(id, &token)
        .await
        .unwrap()
        .expect("the invite should be found");
    assert_eq!(found.email, email("ada@example.com"));
    assert_eq!(found.state, InviteState::Usable);
    assert!(found.token_matches);

    // Another token is the key having changed: the invite is found, and the digest differs.
    let other = store
        .find_invite_for_delivery(id, &InviteToken::generate())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other.state, InviteState::Usable);
    assert!(!other.token_matches);

    // The account id is not an invite id, and neither is an unknown one.
    for unknown in [admin.id().as_uuid(), Uuid::new_v4()] {
        assert!(
            store
                .find_invite_for_delivery(unknown, &token)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn an_invite_for_delivery_reports_expired_revoked_and_accepted() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;

    let (expired, expired_token, expired_id) =
        invite_with_message_id(&store, &owner, "expired@example.com").await;
    sqlx::query(
        "UPDATE invites SET expires_at = now() - interval '1 second' WHERE account_id = $1",
    )
    .bind(expired.id().as_uuid())
    .execute(&db.pool())
    .await
    .unwrap();

    let (revoked, revoked_token, revoked_id) =
        invite_with_message_id(&store, &owner, "revoked@example.com").await;
    store
        .revoke_invites(
            &revoked.id(),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteRevoked,
                &revoked,
            ),
        )
        .await
        .unwrap();

    let (accepted, accepted_token, accepted_id) =
        invite_with_message_id(&store, &owner, "accepted@example.com").await;
    accept(&store, &accepted_token).await;

    for (account, token, id, state) in [
        (expired, expired_token, expired_id, InviteState::Expired),
        (revoked, revoked_token, revoked_id, InviteState::Revoked),
        (accepted, accepted_token, accepted_id, InviteState::Accepted),
    ] {
        let found = store
            .find_invite_for_delivery(id.as_uuid(), &token)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.state, state, "{}", account.email().as_ref());
        assert!(found.token_matches);
    }
}

#[tokio::test]
async fn a_resent_invite_makes_the_first_one_revoked_through_its_own_row() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, first, first_message) =
        invite_with_message_id(&store, &owner, "ada@example.com").await;
    let first_id = first_message.as_uuid();
    let (message, second) = invite_message(admin.id());
    let second_id = message.id().as_uuid();
    store
        .save_invite(
            &admin,
            Some(AccountStatus::Invited),
            &second,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteResent,
                &admin,
            ),
            &message,
        )
        .await
        .unwrap();

    let replaced = store
        .find_invite_for_delivery(first_id, &first)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replaced.state, InviteState::Revoked);
    assert!(replaced.token_matches);

    let current = store
        .find_invite_for_delivery(second_id, &second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.state, InviteState::Usable);
    assert!(current.token_matches);

    // Each row is judged by its own digest: the first message's token is not the second row's.
    let crossed = store
        .find_invite_for_delivery(second_id, &first)
        .await
        .unwrap()
        .unwrap();
    assert!(!crossed.token_matches);
}

#[tokio::test]
async fn an_invited_account_shows_where_its_current_invites_email_stands() {
    let db = spawn_db().await;
    let store = store(&db);
    let owner = insert_owner(&store, "ursula@example.com").await;
    let (admin, _) = invite(&store, &owner, "ada@example.com").await;
    let exec = |sql: &'static str| {
        let pool = db.pool();
        let id = admin.id().as_uuid();
        async move {
            sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
        }
    };
    let shown = || async {
        let listed = store.list_accounts().await.unwrap();
        let of = |id| {
            listed
                .iter()
                .find(|l| l.account.id() == id)
                .unwrap()
                .invite_email
        };
        assert_eq!(of(owner.id()), None);
        of(admin.id())
    };

    assert_eq!(shown().await, Some(MessageStatus::Pending));
    exec("UPDATE outbox_messages SET status = 'dead', completed_at = now() WHERE subject_id = $1")
        .await;
    assert_eq!(shown().await, Some(MessageStatus::Dead));
    exec("UPDATE invites SET expires_at = now() - interval '1 hour' WHERE account_id = $1").await;
    assert_eq!(
        shown().await,
        Some(MessageStatus::Dead),
        "an expired Invite's Dead email was hidden"
    );

    // Resent and delivered; the new email's record is then deleted before the older Dead one's.
    let (message, token) = invite_message(admin.id());
    store
        .save_invite(
            &admin,
            Some(AccountStatus::Invited),
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::hours(72),
            &event(
                Actor::Account(owner.id()),
                AuditAction::InviteResent,
                &admin,
            ),
            &message,
        )
        .await
        .unwrap();
    assert_eq!(shown().await, Some(MessageStatus::Pending));
    exec("DELETE FROM outbox_messages WHERE subject_id = $1 AND status = 'pending'").await;
    assert_eq!(shown().await, None, "an older Invite's email was shown");
}
