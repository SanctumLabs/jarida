//! The Postgres adapters for Publishers, run as the runtime role `jarida_app`: their Accounts,
//! Publisher Profiles, Verification Tokens and review in the access datastore, and the standing
//! a Publisher's publish re-checks in the newsletter datastore. Rows are read back through the
//! owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use claims::{assert_matches, assert_none, assert_ok, assert_some};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::entities::publisher_profile::{
    Change, ProfileChanges, PublisherProfile,
};
use jarida_lib::domain::access::ports::access_datastore::{
    AccessDatastorePort, ConsumeVerificationError, InsertPublisherError, RequestOutcome,
    SaveProfileError,
};
use jarida_lib::domain::access::ports::dto::authenticated_account::PublisherStanding;
use jarida_lib::domain::access::values::{
    AccountStatus, DisplayName, LegalName, Organisation, PasswordHash, PublisherDescription,
    ReviewStatus, Role, VerificationToken,
};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::newsletter::Newsletter;
use jarida_lib::domain::newsletter::ports::dto::newsletter::Page;
use jarida_lib::domain::newsletter::ports::newsletter_datastore::{
    NewsletterDatastorePort, UpdateNewsletterStoreError,
};
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::newsletter_status::NewsletterStatus;
use jarida_lib::domain::newsletter::values::slug::Slug;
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
}

async fn try_sign_up(
    store: &AccessDatastore,
    raw_email: &str,
) -> Result<SignedUp, InsertPublisherError> {
    let account = Account::unverified_publisher(email(raw_email));
    let profile = PublisherProfile::new(account.id(), DisplayName::new("Ada Weekly").unwrap());
    let token = VerificationToken::generate();
    store
        .insert_publisher(
            &account,
            &profile,
            &token,
            Utc::now() + TimeDelta::hours(24),
            &account_event(
                Actor::Account(account.id()),
                AuditAction::PublisherSignedUp,
                &account.id(),
            ),
        )
        .await?;
    Ok(SignedUp {
        account,
        profile,
        token,
    })
}

async fn sign_up(store: &AccessDatastore, raw_email: &str) -> SignedUp {
    try_sign_up(store, raw_email)
        .await
        .expect("Failed to sign up")
}

async fn try_consume(
    store: &AccessDatastore,
    account: &Account,
) -> Result<(), ConsumeVerificationError> {
    let mut account = account.clone();
    account.verify_email().unwrap();
    store
        .consume_verification(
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
    try_consume(store, &signed_up.account)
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
        )
        .await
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
        if blocked > 0 {
            return;
        }
        assert!(
            !task.is_finished(),
            "the task finished without waiting on a lock in `{fragment}`"
        );
        assert!(
            Instant::now() < deadline,
            "no backend waited on a lock in `{fragment}` within {LOCK_WAIT_TIMEOUT:?}"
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

    // Two uses at once: exactly one verifies the Account.
    let (first, second) = tokio::join!(
        try_consume(&store, &signed_up.account),
        try_consume(&store, &signed_up.account)
    );
    let outcomes = [first, second];
    assert_eq!(outcomes.iter().filter(|o| o.is_ok()).count(), 1);
    assert!(
        outcomes
            .iter()
            .any(|o| matches!(o, Err(ConsumeVerificationError::AlreadyUsed)))
    );
    assert_matches!(
        try_consume(&store, &signed_up.account).await,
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
    let late = VerificationToken::generate();
    store
        .replace_verification_token(
            &id,
            &late,
            Utc::now() + TimeDelta::hours(24),
            &account_event(cli(), AuditAction::PublisherVerificationResent, &id),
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
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_resend_replaces_the_usable_token_of_an_unverified_account() {
    let db = spawn_db().await;
    let store = store(&db);
    let signed_up = sign_up(&store, "ada@example.com").await;
    let id = signed_up.account.id();

    let fresh = VerificationToken::generate();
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

    for minutes_ago in [50, 40, 30] {
        assert_eq!(
            store
                .record_verification_request(&ada, at(minutes_ago), period_start, 3)
                .await
                .unwrap(),
            RequestOutcome::Allowed
        );
    }
    // Over the limit, in any letter case, and nothing is recorded.
    for raw in ["ada@example.com", "ADA@example.com"] {
        assert_eq!(
            store
                .record_verification_request(&email(raw), at(20), period_start, 3)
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
            .record_verification_request(&email("grace@example.com"), at(20), period_start, 3)
            .await
            .unwrap(),
        RequestOutcome::Allowed
    );

    // The period rolls: once the oldest request falls out of it, one more is allowed, and the
    // requests from before the period are forgotten.
    let later_start = at(45);
    assert_eq!(
        store
            .record_verification_request(&ada, at(0), later_start, 3)
            .await
            .unwrap(),
        RequestOutcome::Allowed
    );
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM verification_requests WHERE lower(email) = 'ada@example.com'"
        )
        .await,
        3
    );

    // Concurrent requests for one address cannot burst past the limit.
    let burst = email("burst@example.com");
    let tasks: Vec<_> = (0..10)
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
                    )
                    .await
            })
        })
        .collect();
    wait_until_blocked(&db, "publisher_profiles", &edits[0]).await;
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
        .list_review_queue(Page::new(1, 10).unwrap())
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
            .list_review_queue(Page::new(2, 3).unwrap())
            .await
            .unwrap(),
        [second_review]
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn change_records_never_hold_the_legal_name() {
    let db = spawn_db().await;
    let store = store(&db);
    let admin = owner(&store).await;
    let signed_up = sign_up(&store, "ada@example.com").await;
    try_consume(&store, &signed_up.account).await.unwrap();
    let mut profile = signed_up.profile.clone();
    verified(&store, &mut profile, &admin).await;
    let resent = VerificationToken::generate();
    let unverified = sign_up(&store, "grace@example.com").await;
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
    assert_no_unmatched_changes(&pool).await;
}
