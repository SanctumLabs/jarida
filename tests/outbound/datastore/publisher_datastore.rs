//! The Postgres adapters for Publishers, run as the runtime role `jarida_app`: their Accounts,
//! Publisher Profiles, Verification Tokens and review in the access datastore, and the standing
//! a Publisher's publish re-checks in the newsletter datastore. Rows are read back through the
//! owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use crate::conf::test_invites::invite_message;
use crate::conf::test_verifications::verification_message;
use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use claims::{assert_matches, assert_none, assert_ok, assert_some};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::entities::publisher_profile::{
    Change, ProfileChanges, PublisherProfile,
};
use jarida_lib::domain::access::outbox::AccessOutbox;
use jarida_lib::domain::access::ports::access_datastore::{
    AccessDatastorePort, ConsumeVerificationError, InsertPublisherError, RequestOutcome,
    SaveProfileError, TakeOverSignUpError, VerificationState,
};
use jarida_lib::domain::access::ports::dto::authenticated_account::PublisherStanding;
use jarida_lib::domain::access::values::{
    AccountStatus, DisplayName, LegalName, Organisation, PasswordHash, PostalAddress,
    PublisherDescription, Reason, ReviewStatus, Role, VerificationToken,
};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::newsletter::Newsletter;
use jarida_lib::domain::newsletter::ports::dto::newsletter::Page;
use jarida_lib::domain::newsletter::ports::newsletter_datastore::{
    ConfirmImageStoreError, NewsletterDatastorePort, SaveNewsletterError,
    StartImageUploadStoreError, UpdateNewsletterStoreError,
};
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::image_content_type::ImageContentType;
use jarida_lib::domain::newsletter::values::image_kind::ImageKind;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::newsletter_status::NewsletterStatus;
use jarida_lib::domain::newsletter::values::object_key::ObjectKey;
use jarida_lib::domain::newsletter::values::slug::Slug;
use jarida_lib::domain::outbox::values::outbox_message::OutboxMessage;
use jarida_lib::domain::shared::ids::{AccountId, NewsletterId};
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::access_datastore::AccessDatastore;
use jarida_lib::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

/// How long a test waits for a backend to block on a row lock before failing.
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

const LEGAL_NAME: &str = "Augusta Ada King";

fn store(db: &TestDb) -> AccessDatastore {
    AccessDatastore::new(PostgresClient::new(&db.db_settings()).expect("Failed to build a client"))
}

fn newsletters(db: &TestDb) -> NewsletterDatastore {
    NewsletterDatastore::new(
        PostgresClient::new(&db.db_settings()).expect("Failed to build a client"),
    )
}

fn email(raw: &str) -> EmailAddress {
    EmailAddress::new(raw).unwrap()
}

fn hash(label: &str) -> PasswordHash {
    PasswordHash::new(format!("$argon2id$v=19$m=65536,t=3,p=4$c2FsdA${label}"))
}

fn sha256(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn cli() -> Actor {
    Actor::Cli {
        os_user: "ops".to_string(),
    }
}

fn account_event(actor: Actor, action: AuditAction, id: &AccountId) -> AuditEvent {
    AuditEvent::now(actor, action, Resource::account(id))
}

/// Microsecond precision, as Postgres stores it.
fn at(minutes_ago: i64) -> DateTime<Utc> {
    (Utc::now() - TimeDelta::minutes(minutes_ago)).trunc_subsecs(6)
}

/// An Owner, the Actor of admin actions.
async fn owner(store: &AccessDatastore) -> Account {
    let owner = Account::owner(email("ursula@example.com"));
    store
        .insert_owner(
            &owner,
            &hash("owner"),
            &account_event(cli(), AuditAction::OwnerCreated, &owner.id()),
        )
        .await
        .expect("Failed to insert an owner");
    owner
}

#[derive(Debug)]
struct SignedUp {
    account: Account,
    profile: PublisherProfile,
    token: VerificationToken,
    /// The id of the verification message, which is also the token's row id.
    message_id: Uuid,
}

async fn try_sign_up(
    store: &AccessDatastore,
    raw_email: &str,
) -> Result<SignedUp, InsertPublisherError> {
    let account = Account::unverified_publisher(email(raw_email));
    let (message, token) = verification_message(account.id());
    insert_publisher(store, &account, &token, Some(&message)).await?;
    Ok(SignedUp {
        profile: PublisherProfile::new(account.id(), DisplayName::new("Ada Weekly").unwrap()),
        account,
        token,
        message_id: message.id().as_uuid(),
    })
}

/// Stores `account` as a new Unverified Publisher with `token`, owing `message` or, over the
/// limit, nothing.
async fn insert_publisher(
    store: &AccessDatastore,
    account: &Account,
    token: &VerificationToken,
    message: Option<&OutboxMessage<AccessOutbox>>,
) -> Result<(), InsertPublisherError> {
    let profile = PublisherProfile::new(account.id(), DisplayName::new("Ada Weekly").unwrap());
    store
        .insert_publisher(
            account,
            &profile,
            token,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(account.id()),
                AuditAction::PublisherSignedUp,
                &account.id(),
            ),
            message,
        )
        .await
}

/// The `(kind, subject_id, seq)` of the outbox message `id`, if it was recorded.
async fn outbox_message(pool: &PgPool, id: Uuid) -> Option<(String, Uuid, i64)> {
    sqlx::query("SELECT kind, subject_id, seq FROM outbox_messages WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
        .map(|row| (row.get("kind"), row.get("subject_id"), row.get("seq")))
}

async fn sign_up(store: &AccessDatastore, raw_email: &str) -> SignedUp {
    try_sign_up(store, raw_email)
        .await
        .expect("Failed to sign up")
}

async fn try_consume(
    store: &AccessDatastore,
    signed_up: &SignedUp,
) -> Result<(), ConsumeVerificationError> {
    try_consume_with(store, &signed_up.account, &signed_up.token).await
}

async fn try_consume_with(
    store: &AccessDatastore,
    account: &Account,
    token: &VerificationToken,
) -> Result<(), ConsumeVerificationError> {
    let mut account = account.clone();
    account.verify_email().unwrap();
    store
        .consume_verification(
            token,
            &account,
            &hash("publisher"),
            &account_event(
                Actor::Account(account.id()),
                AuditAction::PublisherEmailVerified,
                &account.id(),
            ),
        )
        .await
}

/// Signs up and verifies a Publisher, returning their Active Account and Profile.
async fn active_publisher(store: &AccessDatastore, raw_email: &str) -> (Account, PublisherProfile) {
    let signed_up = sign_up(store, raw_email).await;
    try_consume(store, &signed_up)
        .await
        .expect("Failed to verify the email address");
    let account = store
        .find_account(&signed_up.account.id())
        .await
        .unwrap()
        .unwrap();
    (account, signed_up.profile)
}

/// Saves `profile` after `change` changed it, as the domain does: over the version it was read
/// at, with an event of `action` by `actor`.
async fn save(
    store: &AccessDatastore,
    profile: &mut PublisherProfile,
    actor: Actor,
    action: AuditAction,
    change: impl FnOnce(&mut PublisherProfile),
) {
    change(profile);
    let read = profile.next_version();
    store
        .save_profile(
            profile,
            &account_event(actor, action, &profile.account_id),
            read,
            None,
        )
        .await
        .expect("Failed to save the profile");
}

fn complete(now: DateTime<Utc>) -> impl FnOnce(&mut PublisherProfile) {
    move |p| {
        p.update(
            ProfileChanges {
                legal_name: Some(LegalName::new(LEGAL_NAME).unwrap()),
                description: Some(PublisherDescription::new("Maths news").unwrap()),
                postal_address: Some(PostalAddress::new("1 Ngong Road, Nairobi").unwrap()),
                ..Default::default()
            },
            now,
        );
    }
}

/// Fills in `profile` and moves it to awaiting review, requested at `requested_at`.
async fn awaiting_review(
    store: &AccessDatastore,
    profile: &mut PublisherProfile,
    requested_at: DateTime<Utc>,
) {
    let me = Actor::Account(profile.account_id);
    save(
        store,
        profile,
        me.clone(),
        AuditAction::PublisherProfileUpdated,
        complete(requested_at),
    )
    .await;
    save(
        store,
        profile,
        me,
        AuditAction::PublisherReviewRequested,
        |p| p.request_review(requested_at).unwrap(),
    )
    .await;
}

/// Moves `profile` to Verified, as `admin`.
async fn verified(store: &AccessDatastore, profile: &mut PublisherProfile, admin: &Account) {
    awaiting_review(store, profile, at(60)).await;
    save(
        store,
        profile,
        Actor::Account(admin.id()),
        AuditAction::PublisherVerified,
        |p| p.verify().unwrap(),
    )
    .await;
}

fn newsletter(by: AccountId, raw_name: &str, status: NewsletterStatus) -> Newsletter {
    let name = NewsletterName::new(raw_name).unwrap();
    let slug = Slug::from_name(&name);
    let mut newsletter = Newsletter::draft(name, slug, Description::new("About it").unwrap(), by);
    if status != NewsletterStatus::Draft {
        newsletter.publish(by, at(120)).unwrap();
    }
    if status == NewsletterStatus::Unpublished {
        newsletter.unpublish().unwrap();
    }
    newsletter
}

async fn insert_newsletter(
    db: &TestDb,
    by: AccountId,
    raw_name: &str,
    status: NewsletterStatus,
) -> Newsletter {
    let newsletter = newsletter(by, raw_name, status);
    newsletters(db)
        .insert(
            &newsletter,
            Utc::now() - TimeDelta::days(30),
            None,
            None,
            &AuditEvent::now(
                Actor::Account(by),
                AuditAction::NewsletterCreated,
                Resource::newsletter(newsletter.id()),
            ),
        )
        .await
        .expect("Failed to insert a newsletter");
    newsletter
}

/// Suspends `profile` as `admin` through the datastore.
async fn suspend(
    store: &AccessDatastore,
    profile: &mut PublisherProfile,
    admin: &Account,
) -> Result<Vec<NewsletterId>, SaveProfileError> {
    profile.suspend().unwrap();
    let read = profile.next_version();
    store
        .suspend_publisher(
            profile,
            &account_event(
                Actor::Account(admin.id()),
                AuditAction::PublisherSuspended,
                &profile.account_id,
            )
            .with_detail("reason", "spam"),
            read,
            &suspended_message(profile.account_id),
        )
        .await
}

fn suspended_message(account_id: AccountId) -> OutboxMessage<AccessOutbox> {
    OutboxMessage::new(AccessOutbox::PublisherSuspended {
        account_id,
        reason: Reason::new("spam").unwrap(),
    })
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn newsletter_status(pool: &PgPool, id: &NewsletterId) -> String {
    sqlx::query_scalar("SELECT status FROM newsletters WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn assert_no_unmatched_changes(pool: &PgPool) {
    assert!(count(pool, "SELECT count(*) FROM change_records").await > 0);
    let unmatched = sqlx::query(UNMATCHED_CHANGES)
        .fetch_all(pool)
        .await
        .unwrap();
    assert!(
        unmatched.is_empty(),
        "{} unmatched change records",
        unmatched.len()
    );
}

/// The `(action, resource_id, reason)` of every Audit Event stored in the transaction of the
/// event of `action`, in the order they were stored.
async fn events_with(pool: &PgPool, action: &str) -> Vec<(String, String, Option<String>)> {
    sqlx::query(
        "SELECT action, resource_id, details ->> 'reason' AS reason FROM audit_events \
         WHERE transaction_id = (SELECT transaction_id FROM audit_events WHERE action = $1) \
         ORDER BY occurred_at, action <> $1, resource_id",
    )
    .bind(action)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|row| (row.get("action"), row.get("resource_id"), row.get("reason")))
    .collect()
}

/// Waits until some backend is waiting on a lock while running a query containing `fragment`,
/// polling `pg_stat_activity` as the owner. Fails after [LOCK_WAIT_TIMEOUT], or if `task` finished
/// first: it was never blocked.
async fn wait_until_blocked<T>(db: &TestDb, fragment: &str, task: &tokio::task::JoinHandle<T>) {
    wait_until_all_blocked(db, fragment, std::slice::from_ref(task)).await;
}

/// Waits until as many backends as there are `tasks` are waiting on a lock while running a
/// query containing `fragment`. Fails after [LOCK_WAIT_TIMEOUT], or if a task finished first.
async fn wait_until_all_blocked<T>(
    db: &TestDb,
    fragment: &str,
    tasks: &[tokio::task::JoinHandle<T>],
) {
    let want = i64::try_from(tasks.len()).unwrap();
    let deadline = Instant::now() + LOCK_WAIT_TIMEOUT;
    loop {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND query LIKE '%' || $1 || '%'",
        )
        .bind(fragment)
        .fetch_one(&db.pool())
        .await
        .expect("Failed to read pg_stat_activity.");
        if blocked >= want {
            return;
        }
        assert!(
            tasks.iter().all(|task| !task.is_finished()),
            "a task finished without waiting on a lock in `{fragment}`"
        );
        assert!(
            Instant::now() < deadline,
            "only {blocked} of {want} backends waited on a lock in `{fragment}` within \
             {LOCK_WAIT_TIMEOUT:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Opens a transaction on the owner pool that records an Audit Event of `action` by `by` first,
/// as the datastores do.
async fn begin_audited(db: &TestDb, by: AccountId, action: &str) -> Transaction<'static, Postgres> {
    let mut tx = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT set_config('jarida.actor', 'account:' || $1::text, true)")
        .bind(by.as_uuid())
        .execute(&mut *tx)
        .await
        .expect("Failed to tag the transaction with its actor.");
    sqlx::query(
        "INSERT INTO audit_events \
            (id, occurred_at, actor_kind, actor_account_id, action, resource_type, resource_id) \
         VALUES ($1, now(), 'account', $2, $3, 'account', $2::text)",
    )
    .bind(Uuid::new_v4())
    .bind(by.as_uuid())
    .bind(action)
    .execute(&mut *tx)
    .await
    .expect("Failed to record the audit event.");
    tx
}

#[tokio::test]
async fn sign_up_stores_an_unverified_account_profile_and_hashed_token() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "Ada@Example.com").await;
    let id = signed_up.account.id();

    let account = assert_some!(store.find_account(&id).await.unwrap());
    assert_eq!(account.role(), Role::Publisher);
    assert_eq!(account.status(), AccountStatus::Unverified);
    // No Credential until the email address is verified.
    assert_none!(store.find_password_hash(&id).await.unwrap());

    let profile = assert_some!(store.find_publisher_profile(&id).await.unwrap());
    assert_eq!(profile, signed_up.profile);
    assert_eq!(profile.version, 0);
    assert_eq!(profile.review_status, ReviewStatus::NotSubmitted);

    // Only the digest is stored, as for Invite Tokens.
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT token_hash FROM verification_tokens WHERE account_id = $1")
            .bind(id.as_uuid())
            .fetch_all(&db.pool())
            .await
            .unwrap();
    assert_eq!(stored, [sha256(signed_up.token.as_ref())]);

    let found = assert_some!(store.find_verification(&signed_up.token).await.unwrap());
    assert_eq!(found.account, signed_up.account);
    assert!(found.expires_at > Utc::now() + TimeDelta::hours(23));
    assert_none!(
        store
            .find_verification(&VerificationToken::generate())
            .await
            .unwrap()
    );

    // The event and the rows commit in one transaction, by the new Account.
    let event = sqlx::query(
        "SELECT actor_account_id, resource_id FROM audit_events WHERE action = 'publisher.signed_up'",
    )
    .fetch_one(&db.pool())
    .await
    .unwrap();
    assert_eq!(
        event.get::<Option<Uuid>, _>("actor_account_id"),
        Some(id.as_uuid())
    );
    assert_eq!(
        event.get::<String, _>("resource_id"),
        id.as_uuid().to_string()
    );

    // A second sign-up of the address, in any letter case, stores nothing.
    assert_matches!(
        try_sign_up(&store, "ada@EXAMPLE.com").await,
        Err(InsertPublisherError::EmailTaken)
    );
    assert_eq!(count(&db.pool(), "SELECT count(*) FROM accounts").await, 1);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM publisher_profiles").await,
        1
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM verification_tokens").await,
        1
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        1
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_verification_token_is_single_use() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();

    // Two uses wait on the Account's row, held by a third transaction, then race: exactly one
    // verifies the Account.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id.as_uuid())
        .execute(&mut *holder)
        .await
        .unwrap();
    let uses: Vec<_> = (0..2)
        .map(|_| {
            let store = store.clone();
            let account = signed_up.account.clone();
            let token = signed_up.token.clone();
            tokio::spawn(async move { try_consume_with(&store, &account, &token).await })
        })
        .collect();
    wait_until_all_blocked(&db, "UPDATE accounts SET", &uses).await;
    holder.commit().await.unwrap();
    let mut outcomes = Vec::new();
    for task in uses {
        outcomes.push(task.await.unwrap());
    }
    assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1);
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Err(ConsumeVerificationError::AlreadyUsed)))
    );
    assert_matches!(
        try_consume(&store, &signed_up).await,
        Err(ConsumeVerificationError::AlreadyUsed)
    );

    let account = store.find_account(&id).await.unwrap().unwrap();
    assert_eq!(account.status(), AccountStatus::Active);
    assert_eq!(
        store.find_password_hash(&id).await.unwrap(),
        Some(hash("publisher"))
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM credentials").await,
        1
    );
    assert_none!(store.find_verification(&signed_up.token).await.unwrap());
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'publisher.email_verified'"
        )
        .await,
        1
    );

    // An Active Account gets no new token, and no event.
    let (late_message, late) = verification_message(id);
    store
        .replace_verification_token(
            &id,
            &late,
            Utc::now() + TimeDelta::hours(24),
            &account_event(cli(), AuditAction::PublisherVerificationResent, &id),
            &late_message,
        )
        .await
        .unwrap();
    assert_none!(store.find_verification(&late).await.unwrap());
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'publisher.verification_resent'"
        )
        .await,
        0
    );
    // Nor any email.
    assert_none!(outbox_message(&db.pool(), late_message.id().as_uuid()).await);
    assert_no_unmatched_changes(&db.pool()).await;
}

/// A resend that commits between the lookup of a token and its use replaces it, so the use is
/// refused and changes nothing; the resent token still verifies.
#[tokio::test]
async fn a_token_replaced_after_its_lookup_does_not_verify() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();
    assert_some!(store.find_verification(&signed_up.token).await.unwrap());
    let (fresh_message, fresh) = verification_message(id);
    store
        .replace_verification_token(
            &id,
            &fresh,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(id),
                AuditAction::PublisherVerificationResent,
                &id,
            ),
            &fresh_message,
        )
        .await
        .unwrap();

    assert_matches!(
        try_consume(&store, &signed_up).await,
        Err(ConsumeVerificationError::AlreadyUsed)
    );

    let account = store.find_account(&id).await.unwrap().unwrap();
    assert_eq!(account.status(), AccountStatus::Unverified);
    assert_none!(store.find_password_hash(&id).await.unwrap());
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'publisher.email_verified'"
        )
        .await,
        0
    );
    assert_some!(store.find_verification(&fresh).await.unwrap());
    assert_ok!(try_consume_with(&store, &signed_up.account, &fresh).await);
    assert_no_unmatched_changes(&db.pool()).await;
}

/// Takes over `signed_up` as an Invited Admin, judging its links live at `now`.
async fn take_over(
    store: &AccessDatastore,
    owner: &Account,
    signed_up: &SignedUp,
    now: DateTime<Utc>,
) -> Result<(), TakeOverSignUpError> {
    let mut account = signed_up.account.clone();
    account.take_over_abandoned_sign_up().unwrap();
    let (message, token) = invite_message(account.id());
    store
        .take_over_abandoned_sign_up(
            &account,
            &token,
            &owner.id(),
            Utc::now() + TimeDelta::days(7),
            now,
            &account_event(
                Actor::Account(owner.id()),
                AuditAction::AccountInvited,
                &account.id(),
            )
            .with_detail("took_over", "abandoned_publisher_sign_up"),
            &message,
        )
        .await
}

async fn role_and_status(pool: &PgPool, id: &AccountId) -> (String, String) {
    let row = sqlx::query("SELECT role, status FROM accounts WHERE id = $1")
        .bind(id.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap();
    (row.get("role"), row.get("status"))
}

async fn count_for(pool: &PgPool, sql: &str, id: &AccountId) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(id.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_invite_takes_over_an_abandoned_sign_up() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();

    // A day and more later, the only link has expired.
    assert_ok!(
        take_over(
            &store,
            &admin,
            &signed_up,
            Utc::now() + TimeDelta::hours(25)
        )
        .await
    );

    let pool = db.pool();
    assert_eq!(
        role_and_status(&pool, &id).await,
        ("admin".to_string(), "invited".to_string())
    );
    assert_none!(store.find_publisher_profile(&id).await.unwrap());
    assert_eq!(
        count_for(
            &pool,
            "SELECT count(*) FROM publisher_profiles WHERE account_id = $1",
            &id
        )
        .await,
        0
    );
    assert_eq!(
        count_for(
            &pool,
            "SELECT count(*) FROM verification_tokens \
             WHERE account_id = $1 AND used_at IS NULL AND replaced_at IS NULL",
            &id
        )
        .await,
        0
    );
    assert_eq!(
        count_for(
            &pool,
            "SELECT count(*) FROM invites WHERE account_id = $1 AND revoked_at IS NULL",
            &id
        )
        .await,
        1
    );
    assert_none!(store.find_verification(&signed_up.token).await.unwrap());
    assert_eq!(
        events_with(&pool, "account.invited").await,
        [(
            "account.invited".to_string(),
            id.as_uuid().to_string(),
            None
        )]
    );
    assert_no_unmatched_changes(&pool).await;
}

async fn outbox_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM outbox_messages")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_invite_does_not_take_over_a_sign_up_whose_link_is_live() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();
    let messages = outbox_count(&db.pool()).await;

    assert_matches!(
        take_over(&store, &admin, &signed_up, Utc::now()).await,
        Err(TakeOverSignUpError::SignUpPending)
    );

    let pool = db.pool();
    assert_eq!(outbox_count(&pool).await, messages);
    assert_eq!(
        role_and_status(&pool, &id).await,
        ("publisher".to_string(), "unverified".to_string())
    );
    assert_some!(store.find_publisher_profile(&id).await.unwrap());
    assert_some!(store.find_verification(&signed_up.token).await.unwrap());
    assert_eq!(
        count_for(
            &pool,
            "SELECT count(*) FROM invites WHERE account_id = $1",
            &id
        )
        .await,
        0
    );
}

/// A resend holds the Account's row while it stores a fresh link, so a takeover that waits on
/// it sees that link once it commits and is refused: no live link is left on an Admin Account.
#[tokio::test]
async fn a_takeover_waiting_on_a_resend_is_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();

    let mut resend = begin_audited(&db, id, "publisher.verification_resent").await;
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id.as_uuid())
        .execute(&mut *resend)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE verification_tokens SET replaced_at = now() \
         WHERE account_id = $1 AND replaced_at IS NULL",
    )
    .bind(id.as_uuid())
    .execute(&mut *resend)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO verification_tokens (id, token_hash, account_id, expires_at) \
         VALUES ($1, $2, $3, now() + interval '48 hours')",
    )
    .bind(Uuid::new_v4())
    .bind(sha256(VerificationToken::generate().as_ref()))
    .bind(id.as_uuid())
    .execute(&mut *resend)
    .await
    .unwrap();

    let messages = outbox_count(&db.pool()).await;
    let takeover = {
        let store = store.clone();
        let admin = admin.clone();
        tokio::spawn(async move {
            take_over(
                &store,
                &admin,
                &signed_up,
                Utc::now() + TimeDelta::hours(25),
            )
            .await
        })
    };
    wait_until_blocked(&db, "FROM accounts WHERE id", &takeover).await;
    resend.commit().await.unwrap();

    assert_matches!(
        takeover.await.unwrap(),
        Err(TakeOverSignUpError::SignUpPending)
    );
    assert_eq!(outbox_count(&db.pool()).await, messages);
    assert_eq!(
        role_and_status(&db.pool(), &id).await,
        ("publisher".to_string(), "unverified".to_string())
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn old_verification_requests_are_deleted_and_recent_ones_kept() {
    let db = spawn_db().await;
    let store = store(&db);
    let now = Utc::now();
    for (raw_email, minutes_ago) in [
        ("ada@example.com", 120),
        ("grace@example.com", 61),
        ("ada@example.com", 59),
        ("grace@example.com", 0),
    ] {
        store
            .record_verification_request(
                &email(raw_email),
                now - TimeDelta::minutes(minutes_ago),
                now - TimeDelta::days(1),
                100,
            )
            .await
            .unwrap();
    }

    let deleted = store
        .delete_verification_requests_before(now - TimeDelta::minutes(60))
        .await
        .unwrap();

    assert_eq!(deleted, 2);
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM verification_requests").await,
        2
    );
    let oldest: DateTime<Utc> =
        sqlx::query_scalar("SELECT min(requested_at) FROM verification_requests")
            .fetch_one(&db.pool())
            .await
            .unwrap();
    assert!(oldest >= now - TimeDelta::minutes(60), "{oldest}");
}

#[tokio::test]
async fn a_resend_replaces_the_usable_token_of_an_unverified_account() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();

    let (fresh_message, fresh) = verification_message(id);
    store
        .replace_verification_token(
            &id,
            &fresh,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(id),
                AuditAction::PublisherVerificationResent,
                &id,
            ),
            &fresh_message,
        )
        .await
        .unwrap();

    assert_none!(store.find_verification(&signed_up.token).await.unwrap());
    let found = assert_some!(store.find_verification(&fresh).await.unwrap());
    assert_eq!(found.account.id(), id);
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM verification_tokens WHERE replaced_at IS NOT NULL"
        )
        .await,
        1
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn the_request_count_is_per_address_and_rolling() {
    let db = spawn_db().await;
    let store = store(&db);
    let ada = email("ada@example.com");
    let period_start = at(60);
    let minutes = |n: i64| period_start + TimeDelta::minutes(n);

    // The first request is exactly at the period's start: it counts.
    for at in [minutes(0), minutes(10), minutes(20)] {
        assert_eq!(
            store
                .record_verification_request(&ada, at, period_start, 3)
                .await
                .unwrap(),
            RequestOutcome::Allowed
        );
    }
    // Over the limit, in any letter case, and nothing is recorded.
    for raw in ["ada@example.com", "ADA@example.com"] {
        assert_eq!(
            store
                .record_verification_request(&email(raw), minutes(30), period_start, 3)
                .await
                .unwrap(),
            RequestOutcome::Limited
        );
    }
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM verification_requests").await,
        3
    );
    // Another address has its own count.
    assert_eq!(
        store
            .record_verification_request(&email("grace@example.com"), minutes(30), period_start, 3)
            .await
            .unwrap(),
        RequestOutcome::Allowed
    );

    // The period rolls: once its start passes the oldest request, one more is allowed, and the
    // requests from before the period are forgotten. The request at the new start still counts.
    let later_start = minutes(10);
    assert_eq!(
        store
            .record_verification_request(&ada, minutes(40), later_start, 3)
            .await
            .unwrap(),
        RequestOutcome::Allowed
    );
    let kept: Vec<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT requested_at FROM verification_requests \
         WHERE lower(email) = 'ada@example.com' ORDER BY requested_at",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(kept, [minutes(10), minutes(20), minutes(40)]);
    assert_eq!(
        store
            .record_verification_request(&ada, minutes(50), later_start, 3)
            .await
            .unwrap(),
        RequestOutcome::Limited
    );

    // Concurrent requests for one address cannot burst past the limit: they all wait on the
    // address's lock, held by another transaction, then go one at a time.
    let burst = email("burst@example.com");
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('jarida.verification_requests'), hashtext($1))",
    )
    .bind("burst@example.com")
    .execute(&mut *holder)
    .await
    .unwrap();
    let tasks: Vec<_> = (0..6)
        .map(|_| {
            let store = store.clone();
            let burst = burst.clone();
            tokio::spawn(async move {
                store
                    .record_verification_request(&burst, Utc::now(), period_start, 3)
                    .await
                    .unwrap()
            })
        })
        .collect();
    wait_until_all_blocked(&db, "pg_advisory_xact_lock", &tasks).await;
    holder.commit().await.unwrap();
    let mut allowed = 0;
    for task in tasks {
        if task.await.unwrap() == RequestOutcome::Allowed {
            allowed += 1;
        }
    }
    assert_eq!(allowed, 3);

    // A rate-limit log, not audited.
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        0
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM change_records").await,
        0
    );
}

#[tokio::test]
async fn a_save_from_a_stale_version_is_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let (publisher, profile) = active_publisher(&store, "ada@example.com").await;
    let me = Actor::Account(publisher.id());

    // Two edits read version 0, and save while a third transaction holds the row: exactly one
    // is stored.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *holder)
        .await
        .unwrap();
    let edits: Vec<_> = ["Ada Weekly News", "Ada Daily"]
        .into_iter()
        .map(|name| {
            let store = store.clone();
            let mut edited = profile.clone();
            let me = me.clone();
            tokio::spawn(async move {
                edited.update(
                    ProfileChanges {
                        display_name: Some(DisplayName::new(name).unwrap()),
                        ..Default::default()
                    },
                    Utc::now(),
                );
                let read = edited.next_version();
                store
                    .save_profile(
                        &edited,
                        &account_event(
                            me,
                            AuditAction::PublisherProfileUpdated,
                            &edited.account_id,
                        )
                        .with_detail("fields", "display_name"),
                        read,
                        None,
                    )
                    .await
            })
        })
        .collect();
    wait_until_all_blocked(&db, "FROM publisher_profiles WHERE account_id", &edits).await;
    holder.commit().await.unwrap();
    let mut outcomes = Vec::new();
    for edit in edits {
        outcomes.push(edit.await.unwrap());
    }
    assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1);
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Err(SaveProfileError::Changed)))
    );

    let stored = store
        .find_publisher_profile(&publisher.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.version, 1);
    // The refused save stored nothing, its event included.
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'publisher.profile_updated'"
        )
        .await,
        1
    );

    // A review decided on version 0 is refused too, whatever fields it changed.
    let mut stale = profile.clone();
    stale.review_status = ReviewStatus::AwaitingReview;
    stale.review_requested_at = Some(at(0));
    let read = stale.next_version();
    assert_matches!(
        store
            .save_profile(
                &stale,
                &account_event(me, AuditAction::PublisherReviewRequested, &stale.account_id),
                read,
                None,
            )
            .await,
        Err(SaveProfileError::Changed)
    );
    assert_eq!(
        store
            .find_publisher_profile(&publisher.id())
            .await
            .unwrap()
            .unwrap(),
        stored
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_saved_profile_reads_back_whole() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    save(
        &store,
        &mut profile,
        Actor::Account(publisher.id()),
        AuditAction::PublisherProfileUpdated,
        |p| {
            p.update(
                ProfileChanges {
                    organisation: Change::Set(Organisation::new("Analytical Engines").unwrap()),
                    website: Change::Set(
                        jarida_lib::domain::access::values::Website::new("https://ada.example")
                            .unwrap(),
                    ),
                    country: Change::Set(
                        jarida_lib::domain::access::values::Country::new("GB").unwrap(),
                    ),
                    ..Default::default()
                },
                at(0),
            );
        },
    )
    .await;
    assert_eq!(profile.review_status, ReviewStatus::AwaitingReReview);
    assert_ok!(suspend(&store, &mut profile, &admin).await);

    let stored = store
        .find_publisher_profile(&publisher.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored, profile);
    assert_eq!(
        stored.status_before_suspend,
        Some(ReviewStatus::AwaitingReReview)
    );
    assert_eq!(stored.version, 5);
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn suspension_unpublishes_in_one_transaction_with_events() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let p = publisher.id();
    let first = insert_newsletter(&db, p, "Ada One", NewsletterStatus::Published).await;
    let second = insert_newsletter(&db, p, "Ada Two", NewsletterStatus::Published).await;
    let draft = insert_newsletter(&db, p, "Ada Draft", NewsletterStatus::Draft).await;
    let others =
        insert_newsletter(&db, admin.id(), "Staff News", NewsletterStatus::Published).await;

    let mut unpublished = suspend(&store, &mut profile, &admin).await.unwrap();
    unpublished.sort();
    let mut expected = vec![*first.id(), *second.id()];
    expected.sort();
    assert_eq!(unpublished, expected);

    let pool = db.pool();
    assert_eq!(newsletter_status(&pool, first.id()).await, "unpublished");
    assert_eq!(newsletter_status(&pool, second.id()).await, "unpublished");
    assert_eq!(newsletter_status(&pool, draft.id()).await, "draft");
    assert_eq!(newsletter_status(&pool, others.id()).await, "published");
    let stored = store.find_publisher_profile(&p).await.unwrap().unwrap();
    assert_eq!(stored.review_status, ReviewStatus::Suspended);
    assert_eq!(stored.status_before_suspend, Some(ReviewStatus::Verified));

    // The suspension first, then one event per Newsletter, all in its transaction.
    let events = events_with(&pool, "publisher.suspended").await;
    let mut want = vec![(
        "publisher.suspended".to_string(),
        p.as_uuid().to_string(),
        Some("spam".to_string()),
    )];
    let mut per_newsletter: Vec<_> = expected
        .iter()
        .map(|id| {
            (
                "newsletter.unpublished".to_string(),
                id.as_uuid().to_string(),
                Some("suspended".to_string()),
            )
        })
        .collect();
    per_newsletter.sort();
    want.extend(per_newsletter);
    assert_eq!(events, want);
    assert_no_unmatched_changes(&pool).await;
}

#[tokio::test]
async fn a_suspension_from_a_stale_version_unpublishes_nothing() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let live = insert_newsletter(&db, publisher.id(), "Ada One", NewsletterStatus::Published).await;

    let mut stale = profile.clone();
    stale.version -= 1;
    assert_matches!(
        suspend(&store, &mut stale, &admin).await,
        Err(SaveProfileError::Changed)
    );
    assert_eq!(newsletter_status(&db.pool(), live.id()).await, "published");
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action IN \
             ('publisher.suspended', 'newsletter.unpublished')"
        )
        .await,
        0
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_publish_racing_a_suspension_leaves_it_unpublished() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let read = insert_newsletter(
        &db,
        publisher.id(),
        "Ada One",
        NewsletterStatus::Unpublished,
    )
    .await;

    // A suspension holds the Profile.
    let mut hold = begin_audited(&db, admin.id(), "publisher.suspended").await;
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE publisher_profiles SET review_status = 'suspended', \
         status_before_suspend = 'verified', version = version + 1 WHERE account_id = $1",
    )
    .bind(publisher.id().as_uuid())
    .execute(&mut *hold)
    .await
    .unwrap();

    // The Publisher republishes, having read their standing as Verified.
    let republish = {
        let newsletters = newsletters(&db);
        let mut republished = read.clone();
        republished.publish(publisher.id(), at(0)).unwrap();
        let by = publisher.id();
        tokio::spawn(async move {
            newsletters
                .update(
                    &republished,
                    NewsletterStatus::Unpublished,
                    Some(&PublisherStanding {
                        review_status: ReviewStatus::Verified,
                    }),
                    Utc::now() - TimeDelta::days(30),
                    &AuditEvent::now(
                        Actor::Account(by),
                        AuditAction::NewsletterPublished,
                        Resource::newsletter(republished.id()),
                    ),
                )
                .await
        })
    };
    wait_until_blocked(&db, "publisher_profiles", &republish).await;
    hold.commit().await.unwrap();

    assert_matches!(
        republish.await.unwrap(),
        Err(UpdateNewsletterStoreError::StandingChanged)
    );
    assert_eq!(
        newsletter_status(&db.pool(), read.id()).await,
        "unpublished"
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

fn image_event(by: AccountId, action: AuditAction, newsletter: &Newsletter) -> AuditEvent {
    AuditEvent::now(
        Actor::Account(by),
        action,
        Resource::newsletter(newsletter.id()),
    )
    .with_detail("kind", "icon")
}

/// An image write takes the Profile `FOR SHARE` before the Newsletter row, so one that waits on
/// a suspension sees it once it commits and is refused; later ones are refused outright.
#[tokio::test]
async fn image_writes_racing_a_suspension_are_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let draft = insert_newsletter(&db, publisher.id(), "Ada One", NewsletterStatus::Draft).await;
    let newsletters = newsletters(&db);
    let as_verified = PublisherStanding {
        review_status: ReviewStatus::Verified,
    };
    // A current Icon and a pending upload, stored while they were still Verified.
    let current = ObjectKey::upload(draft.id(), ImageKind::Icon, Uuid::new_v4());
    let pending = ObjectKey::upload(draft.id(), ImageKind::Icon, Uuid::new_v4());
    for key in [&current, &pending] {
        newsletters
            .start_image_upload(
                &draft,
                ImageKind::Icon,
                key,
                Utc::now() + TimeDelta::minutes(15),
                Some(&as_verified),
                &image_event(
                    publisher.id(),
                    AuditAction::NewsletterImageUploadStarted,
                    &draft,
                ),
            )
            .await
            .unwrap();
    }
    let mut with_icon = draft.clone();
    with_icon
        .set_image(ImageKind::Icon, Some(current.clone()))
        .unwrap();
    newsletters
        .confirm_image(
            &with_icon,
            ImageKind::Icon,
            &current,
            12,
            ImageContentType::Png,
            Some(&as_verified),
            &image_event(publisher.id(), AuditAction::NewsletterImageChanged, &draft),
        )
        .await
        .unwrap();
    let images = count(&db.pool(), "SELECT count(*) FROM newsletter_images").await;

    // A suspension holds the Profile.
    let mut hold = begin_audited(&db, admin.id(), "publisher.suspended").await;
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE publisher_profiles SET review_status = 'suspended', \
         status_before_suspend = 'verified', version = version + 1 WHERE account_id = $1",
    )
    .bind(publisher.id().as_uuid())
    .execute(&mut *hold)
    .await
    .unwrap();

    // The Publisher starts another upload, having read their standing as Verified.
    let starting = {
        let newsletters = newsletters.clone();
        let draft = draft.clone();
        let by = publisher.id();
        tokio::spawn(async move {
            newsletters
                .start_image_upload(
                    &draft,
                    ImageKind::Icon,
                    &ObjectKey::upload(draft.id(), ImageKind::Icon, Uuid::new_v4()),
                    Utc::now() + TimeDelta::minutes(15),
                    Some(&PublisherStanding {
                        review_status: ReviewStatus::Verified,
                    }),
                    &image_event(by, AuditAction::NewsletterImageUploadStarted, &draft),
                )
                .await
        })
    };
    wait_until_blocked(&db, "publisher_profiles", &starting).await;
    hold.commit().await.unwrap();

    assert_matches!(
        starting.await.unwrap(),
        Err(StartImageUploadStoreError::StandingChanged)
    );
    let mut confirmed = with_icon.clone();
    confirmed
        .set_image(ImageKind::Icon, Some(pending.clone()))
        .unwrap();
    assert_matches!(
        newsletters
            .confirm_image(
                &confirmed,
                ImageKind::Icon,
                &pending,
                12,
                ImageContentType::Png,
                Some(&as_verified),
                &image_event(publisher.id(), AuditAction::NewsletterImageChanged, &draft),
            )
            .await,
        Err(ConfirmImageStoreError::StandingChanged)
    );
    let mut removed = with_icon.clone();
    removed.set_image(ImageKind::Icon, None).unwrap();
    assert_matches!(
        newsletters
            .remove_image(
                &removed,
                ImageKind::Icon,
                Some(&as_verified),
                &image_event(publisher.id(), AuditAction::NewsletterImageRemoved, &draft),
            )
            .await,
        Err(ConfirmImageStoreError::StandingChanged)
    );

    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM newsletter_images").await,
        images
    );
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM newsletter_images WHERE object_key = ANY($1) ORDER BY status",
    )
    .bind(vec![
        current.as_ref().to_string(),
        pending.as_ref().to_string(),
    ])
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(statuses, ["current", "pending"]);
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action IN \
             ('newsletter.image_changed', 'newsletter.image_removed')"
        )
        .await,
        1
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

/// Two creates by an unreviewed Publisher one below the cap both wait on the Profile, then count
/// one at a time: exactly one is stored.
#[tokio::test]
async fn concurrent_creates_at_the_cap_let_exactly_one_through() {
    let db = spawn_db().await;
    let store = store(&db);
    let (publisher, _) = active_publisher(&store, "ada@example.com").await;
    insert_newsletter(&db, publisher.id(), "Ada One", NewsletterStatus::Draft).await;
    insert_newsletter(&db, publisher.id(), "Ada Two", NewsletterStatus::Draft).await;
    let max = std::num::NonZeroUsize::new(3).unwrap();

    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *holder)
        .await
        .unwrap();
    let creates: Vec<_> = ["Ada Three", "Ada Four"]
        .into_iter()
        .map(|name| {
            let newsletters = newsletters(&db);
            let draft = newsletter(publisher.id(), name, NewsletterStatus::Draft);
            let by = publisher.id();
            tokio::spawn(async move {
                newsletters
                    .insert(
                        &draft,
                        Utc::now() - TimeDelta::days(30),
                        Some(&PublisherStanding {
                            review_status: ReviewStatus::NotSubmitted,
                        }),
                        Some(max),
                        &AuditEvent::now(
                            Actor::Account(by),
                            AuditAction::NewsletterCreated,
                            Resource::newsletter(draft.id()),
                        ),
                    )
                    .await
            })
        })
        .collect();
    wait_until_all_blocked(&db, "publisher_profiles", &creates).await;
    holder.commit().await.unwrap();

    let mut outcomes = Vec::new();
    for create in creates {
        outcomes.push(create.await.unwrap());
    }
    assert_eq!(
        outcomes.iter().filter(|o| o.is_ok()).count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Err(SaveNewsletterError::LimitReached))),
        "{outcomes:?}"
    );
    let owned: i64 = sqlx::query_scalar("SELECT count(*) FROM newsletters WHERE owner_id = $1")
        .bind(publisher.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(owned, 3);
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_suspension_waiting_on_a_publish_unpublishes_it() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let draft = insert_newsletter(&db, publisher.id(), "Ada One", NewsletterStatus::Draft).await;

    // A publish holds the Profile `FOR SHARE`, as the newsletter datastore does, and publishes.
    let mut hold = begin_audited(&db, publisher.id(), "newsletter.published").await;
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR SHARE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE newsletters SET status = 'published', published_at = now(), published_by = $2 \
         WHERE id = $1",
    )
    .bind(draft.id().as_uuid())
    .bind(publisher.id().as_uuid())
    .execute(&mut *hold)
    .await
    .unwrap();

    let suspension = {
        let store = store.clone();
        let admin = admin.clone();
        let mut profile = profile.clone();
        tokio::spawn(async move { suspend(&store, &mut profile, &admin).await })
    };
    wait_until_blocked(&db, "publisher_profiles", &suspension).await;
    hold.commit().await.unwrap();

    assert_eq!(suspension.await.unwrap().unwrap(), vec![*draft.id()]);
    assert_eq!(
        newsletter_status(&db.pool(), draft.id()).await,
        "unpublished"
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn removing_a_publisher_unpublishes_their_newsletters() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let p = publisher.id();
    let live = insert_newsletter(&db, p, "Ada One", NewsletterStatus::Published).await;
    let draft = insert_newsletter(&db, p, "Ada Draft", NewsletterStatus::Draft).await;
    let down = insert_newsletter(&db, p, "Ada Down", NewsletterStatus::Unpublished).await;

    let mut removed = publisher.clone();
    removed.remove();
    store
        .remove_account(
            &removed,
            &account_event(Actor::Account(admin.id()), AuditAction::AccountRemoved, &p),
        )
        .await
        .unwrap();

    let pool = db.pool();
    assert_eq!(newsletter_status(&pool, live.id()).await, "unpublished");
    assert_eq!(newsletter_status(&pool, draft.id()).await, "draft");
    assert_eq!(newsletter_status(&pool, down.id()).await, "unpublished");
    assert_eq!(
        store.find_account(&p).await.unwrap().unwrap().status(),
        AccountStatus::Removed
    );
    assert_eq!(
        events_with(&pool, "account.removed").await,
        [
            ("account.removed".to_string(), p.as_uuid().to_string(), None),
            (
                "newsletter.unpublished".to_string(),
                live.id().as_uuid().to_string(),
                Some("owner_removed".to_string())
            ),
        ]
    );
    // An Admin no longer finds the Publisher.
    assert_none!(store.find_publisher_detail(&p).await.unwrap());
    assert_no_unmatched_changes(&pool).await;
}

#[tokio::test]
async fn an_admin_sees_the_publisher_and_every_newsletter_they_own() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, profile) = active_publisher(&store, "ada@example.com").await;
    let p = publisher.id();
    let live = insert_newsletter(&db, p, "Ada One", NewsletterStatus::Published).await;
    let draft = insert_newsletter(&db, p, "Ada Draft", NewsletterStatus::Draft).await;
    insert_newsletter(&db, admin.id(), "Staff News", NewsletterStatus::Published).await;

    let detail = store.find_publisher_detail(&p).await.unwrap().unwrap();
    assert_eq!(detail.profile, profile);
    assert_eq!(detail.email, *publisher.email());
    assert!(detail.created_at <= Utc::now());
    let listed: Vec<_> = detail
        .newsletters
        .iter()
        .map(|n| (n.id, n.status, n.purged))
        .collect();
    assert_eq!(
        listed,
        [
            (*live.id(), NewsletterStatus::Published, false),
            (*draft.id(), NewsletterStatus::Draft, false),
        ]
    );

    // Only Publishers have a detail.
    assert_none!(store.find_publisher_detail(&admin.id()).await.unwrap());
    assert_none!(store.find_publisher_profile(&admin.id()).await.unwrap());
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn the_review_queue_puts_re_review_first_oldest_first_and_leaves_out_removed() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;

    let (_, mut first_review) = active_publisher(&store, "a@example.com").await;
    let (_, mut second_review) = active_publisher(&store, "b@example.com").await;
    let (_, mut first_re_review) = active_publisher(&store, "c@example.com").await;
    let (_, mut second_re_review) = active_publisher(&store, "d@example.com").await;
    let (removed, mut removed_re_review) = active_publisher(&store, "e@example.com").await;
    let (_, mut not_submitted) = active_publisher(&store, "f@example.com").await;

    awaiting_review(&store, &mut second_review, at(10)).await;
    awaiting_review(&store, &mut first_review, at(50)).await;
    for (profile, requested_at) in [
        (&mut second_re_review, at(5)),
        (&mut first_re_review, at(20)),
        (&mut removed_re_review, at(30)),
    ] {
        verified(&store, profile, &admin).await;
        let me = Actor::Account(profile.account_id);
        save(
            &store,
            profile,
            me,
            AuditAction::PublisherProfileUpdated,
            move |p| {
                p.update(
                    ProfileChanges {
                        legal_name: Some(LegalName::new("Ada Byron").unwrap()),
                        ..Default::default()
                    },
                    requested_at,
                );
            },
        )
        .await;
        assert_eq!(profile.review_status, ReviewStatus::AwaitingReReview);
    }
    let me = Actor::Account(not_submitted.account_id);
    save(
        &store,
        &mut not_submitted,
        me,
        AuditAction::PublisherProfileUpdated,
        complete(at(0)),
    )
    .await;
    let mut gone = removed.clone();
    gone.remove();
    store
        .remove_account(
            &gone,
            &account_event(
                Actor::Account(admin.id()),
                AuditAction::AccountRemoved,
                &gone.id(),
            ),
        )
        .await
        .unwrap();

    let queue = store
        .list_review_queue(None, Page::new(1, 10).unwrap())
        .await
        .unwrap();
    assert_eq!(
        queue,
        [
            first_re_review.clone(),
            second_re_review.clone(),
            first_review.clone(),
            second_review.clone(),
        ]
    );
    assert_eq!(
        store
            .list_review_queue(None, Page::new(2, 3).unwrap())
            .await
            .unwrap(),
        [second_review]
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn an_account_that_is_no_longer_a_publisher_is_no_longer_reviewed() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    awaiting_review(&store, &mut profile, at(10)).await;

    // The Account is removed and stored again as an Invited Admin, keeping its old Profile row.
    // The access service never invites a Publisher (`Account::reinvite` refuses), but an
    // Account invited back before that rule may hold such a row, and the queue must skip it.
    let mut account = publisher.clone();
    account.remove();
    store
        .remove_account(
            &account,
            &account_event(
                Actor::Account(admin.id()),
                AuditAction::AccountRemoved,
                &account.id(),
            ),
        )
        .await
        .unwrap();
    let account = Account::restore(
        account.id(),
        account.email().clone(),
        Role::Admin,
        AccountStatus::Invited,
    );
    let (message, token) = invite_message(account.id());
    store
        .save_invite(
            &account,
            Some(AccountStatus::Removed),
            &token,
            &admin.id(),
            Utc::now() + TimeDelta::hours(72),
            &account_event(
                Actor::Account(admin.id()),
                AuditAction::AccountInvited,
                &account.id(),
            ),
            &message,
        )
        .await
        .unwrap();

    for status in [None, Some(ReviewStatus::AwaitingReview)] {
        let queue = store
            .list_review_queue(status, Page::new(1, 10).unwrap())
            .await
            .unwrap();
        assert!(queue.is_empty(), "{status:?}: {queue:?}");
    }
    assert_none!(store.find_publisher_detail(&account.id()).await.unwrap());
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn the_review_queue_can_be_filtered_to_one_status() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;

    let (_, mut older) = active_publisher(&store, "a@example.com").await;
    let (_, mut newer) = active_publisher(&store, "b@example.com").await;
    let (_, mut waiting) = active_publisher(&store, "c@example.com").await;
    let (_, first_idle) = active_publisher(&store, "d@example.com").await;
    let (_, second_idle) = active_publisher(&store, "e@example.com").await;
    let (removed, mut removed_verified) = active_publisher(&store, "f@example.com").await;
    for (profile, requested_at) in [
        (&mut newer, at(10)),
        (&mut older, at(50)),
        (&mut removed_verified, at(70)),
    ] {
        awaiting_review(&store, profile, requested_at).await;
        save(
            &store,
            profile,
            Actor::Account(admin.id()),
            AuditAction::PublisherVerified,
            |p| p.verify().unwrap(),
        )
        .await;
    }
    awaiting_review(&store, &mut waiting, at(30)).await;
    let mut gone = removed.clone();
    gone.remove();
    store
        .remove_account(
            &gone,
            &account_event(
                Actor::Account(admin.id()),
                AuditAction::AccountRemoved,
                &gone.id(),
            ),
        )
        .await
        .unwrap();
    let page = |number, per_page| Page::new(number, per_page).unwrap();

    // Oldest request first, and a removed Account's Profile is left out.
    assert_eq!(
        store
            .list_review_queue(Some(ReviewStatus::Verified), page(1, 10))
            .await
            .unwrap(),
        [older.clone(), newer.clone()]
    );
    assert_eq!(
        store
            .list_review_queue(Some(ReviewStatus::Verified), page(2, 1))
            .await
            .unwrap(),
        [newer]
    );
    assert_eq!(
        store
            .list_review_queue(Some(ReviewStatus::AwaitingReview), page(1, 10))
            .await
            .unwrap(),
        [waiting.clone()]
    );
    // Never requested: by Account Id.
    let mut idle = vec![first_idle, second_idle];
    idle.sort_by_key(|p| p.account_id.as_uuid());
    assert_eq!(
        store
            .list_review_queue(Some(ReviewStatus::NotSubmitted), page(1, 10))
            .await
            .unwrap(),
        idle
    );
    assert!(
        store
            .list_review_queue(Some(ReviewStatus::Rejected), page(1, 10))
            .await
            .unwrap()
            .is_empty()
    );
    // Without a status it is still the queue: only what waits for an Admin.
    assert_eq!(
        store.list_review_queue(None, page(1, 10)).await.unwrap(),
        [waiting]
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn change_records_never_hold_the_legal_name() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let signed_up = sign_up(&store, "ada@example.com").await;
    try_consume(&store, &signed_up).await.unwrap();
    let mut profile = signed_up.profile.clone();
    verified(&store, &mut profile, &admin).await;
    let unverified = sign_up(&store, "grace@example.com").await;
    let (resent_message, resent) = verification_message(unverified.account.id());
    store
        .replace_verification_token(
            &unverified.account.id(),
            &resent,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(unverified.account.id()),
                AuditAction::PublisherVerificationResent,
                &unverified.account.id(),
            ),
            &resent_message,
        )
        .await
        .unwrap();

    let pool = db.pool();
    assert!(
        count(
            &pool,
            "SELECT count(*) FROM change_records WHERE table_name = 'publisher_profiles'"
        )
        .await
            > 0
    );
    assert!(
        count(
            &pool,
            "SELECT count(*) FROM change_records WHERE table_name = 'verification_tokens'"
        )
        .await
            > 0
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT coalesce(old_row::text, '') || coalesce(new_row::text, '') FROM change_records",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let secrets = [
        LEGAL_NAME.to_string(),
        "legal_name".to_string(),
        "token_hash".to_string(),
        sha256(signed_up.token.as_ref()),
        sha256(unverified.token.as_ref()),
        sha256(resent.as_ref()),
    ];
    for row in &rows {
        for secret in &secrets {
            assert!(
                !row.contains(secret.as_str()),
                "a change record holds {secret}"
            );
        }
    }

    // Every Change Record names its row by the row's key: the Profile by its Account, each
    // Verification Token by its own id, so two tokens of one Account are told apart.
    let unnamed = count(
        &pool,
        "SELECT count(*) FROM change_records c \
         WHERE c.table_name = 'publisher_profiles' \
           AND c.row_id IS DISTINCT FROM coalesce(c.new_row, c.old_row) ->> 'account_id'",
    )
    .await;
    assert_eq!(unnamed, 0);
    let tokens: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, token_hash FROM verification_tokens WHERE account_id = $1")
            .bind(unverified.account.id().as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(tokens.len(), 2);
    for (id, _) in &tokens {
        assert!(
            count(
                &pool,
                &format!(
                    "SELECT count(*) FROM change_records \
                     WHERE table_name = 'verification_tokens' AND row_id = '{id}'"
                ),
            )
            .await
                >= 1,
            "token {id} has no change record naming it"
        );
    }
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM change_records \
             WHERE table_name IN ('publisher_profiles', 'verification_tokens') AND row_id IS NULL"
        )
        .await,
        0
    );
    assert_no_unmatched_changes(&pool).await;
}

#[tokio::test]
async fn a_publish_racing_a_removal_leaves_it_unpublished() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let read = insert_newsletter(
        &db,
        publisher.id(),
        "Ada One",
        NewsletterStatus::Unpublished,
    )
    .await;

    // A removal holds the Profile, as the datastore's removal does, and removes the Account. It
    // does not change the Profile itself.
    let mut hold = begin_audited(&db, admin.id(), "account.removed").await;
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR NO KEY UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query("UPDATE accounts SET status = 'removed' WHERE id = $1")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR UPDATE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();

    // The Publisher republishes, authenticated before the removal.
    let republish = {
        let newsletters = newsletters(&db);
        let mut republished = read.clone();
        republished.publish(publisher.id(), at(0)).unwrap();
        let by = publisher.id();
        tokio::spawn(async move {
            newsletters
                .update(
                    &republished,
                    NewsletterStatus::Unpublished,
                    Some(&PublisherStanding {
                        review_status: ReviewStatus::Verified,
                    }),
                    Utc::now() - TimeDelta::days(30),
                    &AuditEvent::now(
                        Actor::Account(by),
                        AuditAction::NewsletterPublished,
                        Resource::newsletter(republished.id()),
                    ),
                )
                .await
        })
    };
    wait_until_blocked(&db, "publisher_profiles", &republish).await;
    hold.commit().await.unwrap();

    assert_matches!(
        republish.await.unwrap(),
        Err(UpdateNewsletterStoreError::StandingChanged)
    );
    assert_eq!(
        newsletter_status(&db.pool(), read.id()).await,
        "unpublished"
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_removal_waiting_on_a_publish_unpublishes_it() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    verified(&store, &mut profile, &admin).await;
    let draft = insert_newsletter(&db, publisher.id(), "Ada One", NewsletterStatus::Draft).await;

    // A publish holds the Profile `FOR SHARE`, as the newsletter datastore does, and publishes.
    let mut hold = begin_audited(&db, publisher.id(), "newsletter.published").await;
    sqlx::query("SELECT 1 FROM publisher_profiles WHERE account_id = $1 FOR SHARE")
        .bind(publisher.id().as_uuid())
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE newsletters SET status = 'published', published_at = now(), published_by = $2 \
         WHERE id = $1",
    )
    .bind(draft.id().as_uuid())
    .bind(publisher.id().as_uuid())
    .execute(&mut *hold)
    .await
    .unwrap();

    let removal = {
        let store = store.clone();
        let mut removed = publisher.clone();
        removed.remove();
        let event = account_event(
            Actor::Account(admin.id()),
            AuditAction::AccountRemoved,
            &removed.id(),
        );
        tokio::spawn(async move { store.remove_account(&removed, &event).await })
    };
    wait_until_blocked(&db, "publisher_profiles", &removal).await;
    hold.commit().await.unwrap();

    assert_ok!(removal.await.unwrap());
    assert_eq!(
        newsletter_status(&db.pool(), draft.id()).await,
        "unpublished"
    );
    assert_eq!(
        events_with(&db.pool(), "account.removed").await,
        [
            (
                "account.removed".to_string(),
                publisher.id().as_uuid().to_string(),
                None
            ),
            (
                "newsletter.unpublished".to_string(),
                draft.id().as_uuid().to_string(),
                Some("owner_removed".to_string())
            ),
        ]
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_verification_for_delivery_reports_its_account_state_and_digest_match() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.message_id;

    let found = store
        .find_verification_for_delivery(id, &signed_up.token)
        .await
        .unwrap()
        .expect("the token row should be found by its id");
    assert_eq!(found.account, signed_up.account);
    assert_eq!(found.state, VerificationState::Usable);
    assert!(found.token_matches);

    // Another token is the key having changed: found, and the digest differs.
    let other = store
        .find_verification_for_delivery(id, &VerificationToken::generate())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other.state, VerificationState::Usable);
    assert!(!other.token_matches);

    // The account id is not a token id, and neither is an unknown one.
    for unknown in [signed_up.account.id().as_uuid(), Uuid::new_v4()] {
        assert_none!(
            store
                .find_verification_for_delivery(unknown, &signed_up.token)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn a_verification_for_delivery_reports_used_replaced_and_expired() {
    let db = spawn_db().await;
    let store = store(&db);

    let used = sign_up(&store, "used@example.com").await;
    let used_id = used.message_id;
    try_consume(&store, &used).await.unwrap();

    let replaced = sign_up(&store, "replaced@example.com").await;
    let replaced_id = replaced.message_id;
    let account_id = replaced.account.id();
    let (fresh_message, fresh) = verification_message(account_id);
    store
        .replace_verification_token(
            &account_id,
            &fresh,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(account_id),
                AuditAction::PublisherVerificationResent,
                &account_id,
            ),
            &fresh_message,
        )
        .await
        .unwrap();
    let fresh_id = fresh_message.id().as_uuid();

    let expired = sign_up(&store, "expired@example.com").await;
    let expired_id = expired.message_id;
    let mut tx = begin_audited(&db, expired.account.id(), "publisher.signed_up").await;
    sqlx::query(
        "UPDATE verification_tokens SET expires_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(expired_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    for (id, token, state, account) in [
        (used_id, &used.token, VerificationState::Used, &used.account),
        (
            replaced_id,
            &replaced.token,
            VerificationState::Replaced,
            &replaced.account,
        ),
        (
            fresh_id,
            &fresh,
            VerificationState::Usable,
            &replaced.account,
        ),
        (
            expired_id,
            &expired.token,
            VerificationState::Expired,
            &expired.account,
        ),
    ] {
        let found = store
            .find_verification_for_delivery(id, token)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.state, state, "{}", account.email().as_ref());
        assert!(found.token_matches);
    }

    // A used token's account has moved on: the lookup reports the Account as it is now.
    let found = store
        .find_verification_for_delivery(used_id, &used.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.account.status(), AccountStatus::Active);
}

#[tokio::test]
async fn a_sign_up_records_its_verification_message_under_the_token_id() {
    let db = spawn_db().await;
    let store = store(&db);
    let pool = db.pool();

    let signed_up = sign_up(&store, "ada@example.com").await;

    assert_eq!(
        outbox_message(&pool, signed_up.message_id).await,
        Some((
            "publisher_verification".to_string(),
            signed_up.account.id().as_uuid(),
            outbox_message(&pool, signed_up.message_id).await.unwrap().2,
        ))
    );
    let token_id: Uuid =
        sqlx::query_scalar("SELECT id FROM verification_tokens WHERE token_hash = $1")
            .bind(sha256(signed_up.token.as_ref()))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(token_id, signed_up.message_id);

    // A sign-up refused because the address is taken records no message.
    let taken = Account::unverified_publisher(email("ADA@example.com"));
    let (message, token) = verification_message(taken.id());
    assert_matches!(
        insert_publisher(&store, &taken, &token, Some(&message)).await,
        Err(InsertPublisherError::EmailTaken)
    );
    assert_none!(outbox_message(&pool, message.id().as_uuid()).await);
    assert_eq!(outbox_count(&pool).await, 1);
}

/// Over the Verification Request Limit a new address still gets its Account and a token, but
/// owes no email: the token has an id of its own and no outbox row is written.
#[tokio::test]
async fn a_sign_up_over_the_limit_records_no_message() {
    let db = spawn_db().await;
    let store = store(&db);
    let pool = db.pool();
    let account = Account::unverified_publisher(email("ada@example.com"));

    insert_publisher(&store, &account, &VerificationToken::generate(), None)
        .await
        .unwrap();

    assert_eq!(outbox_count(&pool).await, 0);
    assert_eq!(
        count_for(
            &pool,
            "SELECT count(*) FROM verification_tokens WHERE account_id = $1",
            &account.id()
        )
        .await,
        1
    );
}

#[tokio::test]
async fn a_resend_records_its_verification_message_under_the_new_token_id() {
    let db = spawn_db().await;
    let store = store(&db);
    let pool = db.pool();
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();
    let (message, fresh) = verification_message(id);

    store
        .replace_verification_token(
            &id,
            &fresh,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(id),
                AuditAction::PublisherVerificationResent,
                &id,
            ),
            &message,
        )
        .await
        .unwrap();

    let (kind, subject, _) = outbox_message(&pool, message.id().as_uuid())
        .await
        .expect("the resend recorded its message");
    assert_eq!(kind, "publisher_verification");
    assert_eq!(subject, id.as_uuid());
    let token_id: Uuid =
        sqlx::query_scalar("SELECT id FROM verification_tokens WHERE token_hash = $1")
            .bind(sha256(fresh.as_ref()))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(token_id, message.id().as_uuid());
}

#[tokio::test]
async fn an_already_registered_message_is_recorded_on_its_own() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let message = OutboxMessage::new(AccessOutbox::PublisherAlreadyRegistered {
        account_id: admin.id(),
    });

    store.enqueue_access_message(&message).await.unwrap();

    let (kind, subject, _) = outbox_message(&db.pool(), message.id().as_uuid())
        .await
        .expect("the message was recorded");
    assert_eq!(kind, "publisher_already_registered");
    assert_eq!(subject, admin.id().as_uuid());
}

/// A review's email commits with the review, and a review refused for a stale version records
/// none.
#[tokio::test]
async fn a_review_records_its_email_only_when_it_is_stored() {
    let db = spawn_db().await;
    let store = store(&db);
    let pool = db.pool();
    let admin = owner(&store).await;
    let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
    awaiting_review(&store, &mut profile, at(60)).await;
    let id = publisher.id();
    let event = || {
        account_event(
            Actor::Account(admin.id()),
            AuditAction::PublisherVerified,
            &id,
        )
    };

    // Decided on the same version as the verify below, which stores first.
    let mut stale = profile.clone();
    stale.verify().unwrap();
    stale.next_version();
    profile.verify().unwrap();
    let read = profile.next_version();
    let verified = OutboxMessage::new(AccessOutbox::PublisherVerified { account_id: id });
    store
        .save_profile(&profile, &event(), read, Some(&verified))
        .await
        .unwrap();
    let (kind, subject, _) = outbox_message(&pool, verified.id().as_uuid())
        .await
        .expect("the verify recorded its email");
    assert_eq!(kind, "publisher_verified");
    assert_eq!(subject, id.as_uuid());

    let refused = OutboxMessage::new(AccessOutbox::PublisherVerified { account_id: id });
    assert_matches!(
        store
            .save_profile(&stale, &event(), read, Some(&refused))
            .await,
        Err(SaveProfileError::Changed)
    );
    assert_none!(outbox_message(&pool, refused.id().as_uuid()).await);

    let mut suspended = profile.clone();
    let refused = suspended_message(id);
    suspended.suspend().unwrap();
    assert_matches!(
        store
            .suspend_publisher(&suspended, &event(), read, &refused)
            .await,
        Err(SaveProfileError::Changed)
    );
    assert_none!(outbox_message(&pool, refused.id().as_uuid()).await);
    assert_eq!(outbox_count(&pool).await, 2, "the sign-up and the verify");
}

/// The profile version the transaction of the Audit Event with `reason` stored: the order the
/// reviews of one Profile committed in.
async fn version_stored_with(pool: &PgPool, reason: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT (c.new_row ->> 'version')::bigint FROM change_records c \
         JOIN audit_events e ON e.transaction_id = c.transaction_id \
         WHERE c.table_name = 'publisher_profiles' AND e.details ->> 'reason' = $1",
    )
    .bind(reason)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Two reviews of one Account really overlap: the first holds the Profile's lock, paused by a
/// lock a third transaction holds, while the second has started and waits for the Profile. The
/// second's email must still be recorded after the first's, so the outbox's `seq` order is the
/// order the reviews committed in, which the superseded rule relies on. Run twice, so each of
/// `save_profile` and `suspend_publisher` is the second review once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_emails_follow_the_profile_lock() {
    for second_is_a_suspension in [false, true] {
        let db = spawn_db().await;
        let store = store(&db);
        let pool = db.pool();
        let admin = owner(&store).await;
        let (publisher, mut profile) = active_publisher(&store, "ada@example.com").await;
        verified(&store, &mut profile, &admin).await;
        let id = publisher.id();
        insert_newsletter(&db, id, "Ada Weekly", NewsletterStatus::Published).await;
        if second_is_a_suspension {
            suspend(&store, &mut profile, &admin).await.unwrap();
        }
        let by_admin = |action, reason: &str| {
            account_event(Actor::Account(admin.id()), action, &id).with_detail("reason", reason)
        };

        // First: suspend, paused on a Newsletter row; or reinstate, paused writing its Change
        // Record. Either holds the Profile's lock while paused.
        let mut holder = pool.begin().await.unwrap();
        let pause = if second_is_a_suspension {
            // Blocks only Change Records: audit_events has no record_change() insert trigger.
            sqlx::query("LOCK TABLE change_records IN SHARE MODE")
                .execute(&mut *holder)
                .await
                .unwrap();
            "UPDATE publisher_profiles"
        } else {
            sqlx::query("SELECT 1 FROM newsletters WHERE owner_id = $1 FOR UPDATE")
                .bind(id.as_uuid())
                .execute(&mut *holder)
                .await
                .unwrap();
            "FROM newsletters WHERE owner_id"
        };
        let mut reviewed = profile.clone();
        let read = reviewed.next_version();
        let (first_message, first) = if second_is_a_suspension {
            reviewed.reinstate(Utc::now()).unwrap();
            let message = OutboxMessage::new(AccessOutbox::PublisherReinstated { account_id: id });
            let event = by_admin(AuditAction::PublisherReinstated, "first");
            let (store, reviewed, sent) = (store.clone(), reviewed.clone(), message.clone());
            let task = tokio::spawn(async move {
                store
                    .save_profile(&reviewed, &event, read, Some(&sent))
                    .await
            });
            (message, task)
        } else {
            reviewed.suspend().unwrap();
            let message = suspended_message(id);
            let event = by_admin(AuditAction::PublisherSuspended, "first");
            let (store, reviewed, sent) = (store.clone(), reviewed.clone(), message.clone());
            let task = tokio::spawn(async move {
                store
                    .suspend_publisher(&reviewed, &event, read, &sent)
                    .await
                    .map(|_| ())
            });
            (message, task)
        };
        wait_until_blocked(&db, pause, &first).await;

        // Second: decided on the Profile the first review is storing, so it commits after it.
        let mut next = reviewed;
        let read = next.next_version();
        let (second_message, second) = if second_is_a_suspension {
            next.suspend().unwrap();
            let message = suspended_message(id);
            let event = by_admin(AuditAction::PublisherSuspended, "second");
            let (store, sent) = (store.clone(), message.clone());
            let task = tokio::spawn(async move {
                store
                    .suspend_publisher(&next, &event, read, &sent)
                    .await
                    .map(|_| ())
            });
            (message, task)
        } else {
            next.reinstate(Utc::now()).unwrap();
            let message = OutboxMessage::new(AccessOutbox::PublisherReinstated { account_id: id });
            let event = by_admin(AuditAction::PublisherReinstated, "second");
            let (store, sent) = (store.clone(), message.clone());
            let task =
                tokio::spawn(
                    async move { store.save_profile(&next, &event, read, Some(&sent)).await },
                );
            (message, task)
        };
        wait_until_blocked(&db, "FROM publisher_profiles WHERE account_id", &second).await;
        assert!(
            !first.is_finished(),
            "the first review stopped holding the lock"
        );

        holder.commit().await.unwrap();
        assert_ok!(first.await.unwrap());
        assert_ok!(second.await.unwrap());

        let seq = |message: &OutboxMessage<AccessOutbox>| {
            let pool = pool.clone();
            let id = message.id().as_uuid();
            async move { outbox_message(&pool, id).await.unwrap().2 }
        };
        let (first_seq, second_seq) = (seq(&first_message).await, seq(&second_message).await);
        assert!(
            version_stored_with(&pool, "first").await < version_stored_with(&pool, "second").await,
            "the first review committed first"
        );
        assert!(
            first_seq < second_seq,
            "second is a suspension: {second_is_a_suspension}; seq {first_seq} then {second_seq}, \
             but the reviews committed in the other order"
        );
    }
}
