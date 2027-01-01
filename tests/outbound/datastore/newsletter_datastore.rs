//! The Postgres adapter for the newsletter datastore port, run as the runtime role `jarida_app`.
//! Rows are read back through the owner pool.

use crate::conf::test_db::{TestDb, spawn_db};
use crate::conf::test_newsletters::confirmation_request;
use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use claims::{assert_err, assert_matches, assert_none, assert_ok, assert_some};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::ports::access_datastore::AccessDatastorePort;
use jarida_lib::domain::access::values::PasswordHash;
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::newsletter::Newsletter;
use jarida_lib::domain::newsletter::entities::subscriber::Subscriber;
use jarida_lib::domain::newsletter::entities::subscription::Subscription;
use jarida_lib::domain::newsletter::newsletter_purge::PURGE_ACTOR;
use jarida_lib::domain::newsletter::ports::dto::newsletter::Page;
use jarida_lib::domain::newsletter::ports::newsletter_datastore::{
    ConfirmImageStoreError, NewsletterDatastorePort, SaveNewsletterError,
    StartImageUploadStoreError, UpdateNewsletterStoreError,
};
use jarida_lib::domain::newsletter::ports::newsletter_purge::{NewsletterPurgePort, PurgeStep};
use jarida_lib::domain::newsletter::ports::subscription_datastore::{
    EndOutcome, SubscriptionDatastorePort,
};
use jarida_lib::domain::newsletter::values::confirmation_token::ConfirmationToken;
use jarida_lib::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::image_content_type::ImageContentType;
use jarida_lib::domain::newsletter::values::image_kind::ImageKind;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::newsletter_status::NewsletterStatus;
use jarida_lib::domain::newsletter::values::object_key::ObjectKey;
use jarida_lib::domain::newsletter::values::restore_window::RestoreWindow;
use jarida_lib::domain::newsletter::values::slug::Slug;
use jarida_lib::domain::newsletter::values::subscriber_name::SubscriberName;
use jarida_lib::domain::newsletter::values::subscription_status::SubscriptionStatus;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use jarida_lib::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::num::NonZeroU32;
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

/// The query operators run (`make db.audit.unmatched`), read from the file so the test exercises it.
const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

fn store(db: &TestDb) -> NewsletterDatastore {
    NewsletterDatastore::new(
        PostgresClient::new(&db.db_settings()).expect("Failed to build a client"),
    )
}

/// Inserts an Owner, whom the Newsletters under test are created by.
async fn admin(db: &TestDb, raw_email: &str) -> AccountId {
    let accounts = jarida_lib::outbound::datastore::access_datastore::AccessDatastore::new(
        PostgresClient::new(&db.db_settings()).expect("Failed to build a client"),
    );
    let owner = Account::owner(EmailAddress::new(raw_email).unwrap());
    accounts
        .insert_owner(
            &owner,
            &PasswordHash::new("$argon2id$v=19$m=65536,t=3,p=4$c2FsdA$owner".to_string()),
            &AuditEvent::now(
                Actor::Cli {
                    os_user: "ops".to_string(),
                },
                AuditAction::OwnerCreated,
                Resource::account(&owner.id()),
            ),
        )
        .await
        .expect("Failed to insert an owner");
    owner.id()
}

fn name(raw: &str) -> NewsletterName {
    NewsletterName::new(raw).unwrap()
}

fn key(raw: &str) -> ObjectKey {
    ObjectKey::new(raw.to_string()).unwrap()
}

fn draft(by: AccountId, raw_name: &str) -> Newsletter {
    let name = name(raw_name);
    let slug = Slug::from_name(&name);
    Newsletter::draft(name, slug, Description::new("About it").unwrap(), by)
}

fn published(by: AccountId, raw_name: &str, at: DateTime<Utc>) -> Newsletter {
    let mut newsletter = draft(by, raw_name);
    newsletter.publish(by, at.trunc_subsecs(6)).unwrap();
    newsletter
}

fn deleted(by: AccountId, raw_name: &str, at: DateTime<Utc>) -> Newsletter {
    let mut newsletter = draft(by, raw_name);
    newsletter.delete(by, at.trunc_subsecs(6)).unwrap();
    newsletter
}

fn event(by: AccountId, action: AuditAction, newsletter: &Newsletter) -> AuditEvent {
    AuditEvent::now(
        Actor::Account(by),
        action,
        Resource::newsletter(newsletter.id()),
    )
}

fn created(by: AccountId, newsletter: &Newsletter) -> AuditEvent {
    event(by, AuditAction::NewsletterCreated, newsletter)
}

/// Deleted Newsletters deleted before this are Permanently Deleted.
fn purgeable_before() -> DateTime<Utc> {
    Utc::now() - TimeDelta::days(30)
}

async fn insert(
    store: &NewsletterDatastore,
    by: AccountId,
    newsletter: &Newsletter,
) -> Result<Slug, SaveNewsletterError> {
    store
        .insert(
            newsletter,
            purgeable_before(),
            None,
            None,
            &created(by, newsletter),
        )
        .await
}

/// Inserts all of `newsletters` at once, returning each outcome in order.
async fn insert_concurrently(
    store: &NewsletterDatastore,
    by: AccountId,
    newsletters: &[Newsletter],
) -> Vec<Result<Slug, SaveNewsletterError>> {
    let tasks: Vec<_> = newsletters
        .iter()
        .cloned()
        .map(|newsletter| {
            let store = store.clone();
            tokio::spawn(async move { insert(&store, by, &newsletter).await })
        })
        .collect();
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.expect("the insert task panicked"));
    }
    results
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn status_of(pool: &PgPool, newsletter: &Newsletter) -> String {
    sqlx::query_scalar("SELECT status FROM newsletters WHERE id = $1")
        .bind(newsletter.id().as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn slug_of(pool: &PgPool, newsletter: &Newsletter) -> String {
    sqlx::query_scalar("SELECT slug FROM newsletters WHERE id = $1")
        .bind(newsletter.id().as_uuid())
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

/// Issues an upload under `key` for `newsletter`, expiring in `ttl`.
async fn start_upload(
    store: &NewsletterDatastore,
    by: AccountId,
    newsletter: &Newsletter,
    kind: ImageKind,
    object_key: &ObjectKey,
    ttl: TimeDelta,
) {
    store
        .start_image_upload(
            newsletter,
            kind,
            object_key,
            Utc::now() + ttl,
            None,
            &event(by, AuditAction::NewsletterImageUploadStarted, newsletter),
        )
        .await
        .expect("Failed to start an upload");
}

fn upload_key(newsletter: &Newsletter, kind: ImageKind) -> ObjectKey {
    key(&format!(
        "newsletters/{}/{}/{}",
        newsletter.id().as_uuid(),
        kind.as_str(),
        Uuid::new_v4()
    ))
}

async fn confirm(
    store: &NewsletterDatastore,
    by: AccountId,
    newsletter: &Newsletter,
    kind: ImageKind,
    object_key: &ObjectKey,
) -> Result<Option<ObjectKey>, ConfirmImageStoreError> {
    store
        .confirm_image(
            newsletter,
            kind,
            object_key,
            2_048,
            ImageContentType::Png,
            None,
            &event(by, AuditAction::NewsletterImageChanged, newsletter),
        )
        .await
}

#[tokio::test]
async fn a_newsletter_and_its_audit_event_commit_together() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let newsletter = draft(by, "Weekly Rust");

    let slug = assert_ok!(insert(&store, by, &newsletter).await);

    assert_eq!(slug.as_ref(), "weekly-rust");
    let row = sqlx::query("SELECT name, name_key, slug, status FROM newsletters WHERE id = $1")
        .bind(newsletter.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("name"), "Weekly Rust");
    assert_eq!(row.get::<String, _>("name_key"), "weekly rust");
    assert_eq!(row.get::<String, _>("status"), "draft");

    let events = sqlx::query(
        "SELECT a.action, c.app_actor FROM audit_events a \
         JOIN change_records c ON c.transaction_id = a.transaction_id \
         WHERE a.resource_type = 'newsletter' AND c.table_name = 'newsletters'",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].get::<String, _>("action"), "newsletter.created");
    assert_eq!(
        events[0].get::<Option<String>, _>("app_actor"),
        Some(format!("account:{}", by.as_uuid()))
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_refused_insert_leaves_nothing_behind() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    assert_ok!(insert(&store, by, &draft(by, "Weekly Rust")).await);
    let events_before = count(&db.pool(), "SELECT count(*) FROM audit_events").await;

    let duplicate = draft(by, "weekly rust");
    assert_matches!(
        insert(&store, by, &duplicate).await,
        Err(SaveNewsletterError::NameTaken)
    );

    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM newsletters").await,
        1
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events_before
    );
}

#[tokio::test]
async fn names_collide_ignoring_case_and_space() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    assert_ok!(insert(&store, by, &draft(by, "Weekly Rust")).await);
    assert_ok!(insert(&store, by, &draft(by, "Ärzte")).await);

    for raw in ["WEEKLY RUST", "  weekly rust  ", "Weekly rust"] {
        assert_matches!(
            insert(&store, by, &draft(by, raw)).await,
            Err(SaveNewsletterError::NameTaken),
            "{raw:?}"
        );
    }
    // Rust and Postgres can fold non-ASCII text differently, so the domain key decides.
    assert_matches!(
        insert(&store, by, &draft(by, "ÄRZTE")).await,
        Err(SaveNewsletterError::NameTaken)
    );
    assert_matches!(
        insert(&store, by, &draft(by, "ärzte")).await,
        Err(SaveNewsletterError::NameTaken)
    );

    // Renaming collides the same way, and a Newsletter may take its own name in another case.
    let other = draft(by, "Other");
    assert_ok!(insert(&store, by, &other).await);
    let mut renamed = other.clone();
    renamed.rename(name("WEEKLY rust")).unwrap();
    assert_matches!(
        store
            .update(
                &renamed,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUpdated, &renamed)
            )
            .await,
        Err(UpdateNewsletterStoreError::NameTaken)
    );
    let mut recased = other.clone();
    recased.rename(name("OTHER")).unwrap();
    assert_ok!(
        store
            .update(
                &recased,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUpdated, &recased)
            )
            .await
    );
    let stored = assert_some!(store.find(other.id()).await.unwrap());
    assert_eq!(stored.name().as_ref(), "OTHER");
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM newsletters").await,
        3
    );
}

#[tokio::test]
async fn slugs_get_the_first_free_suffix() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;

    let first = draft(by, "Weekly Rust");
    let second = draft(by, "Weekly-Rust!");
    let third = draft(by, "weekly   rust?");
    let unrelated = draft(by, "Weekly Rust Extra");

    assert_eq!(
        assert_ok!(insert(&store, by, &first).await).as_ref(),
        "weekly-rust"
    );
    assert_eq!(
        assert_ok!(insert(&store, by, &second).await).as_ref(),
        "weekly-rust-2"
    );
    assert_eq!(
        assert_ok!(insert(&store, by, &unrelated).await).as_ref(),
        "weekly-rust-extra"
    );
    assert_eq!(
        assert_ok!(insert(&store, by, &third).await).as_ref(),
        "weekly-rust-3"
    );
    let fourth = draft(by, "Weekly: Rust");
    assert_eq!(
        assert_ok!(insert(&store, by, &fourth).await).as_ref(),
        "weekly-rust-4"
    );
    assert_eq!(slug_of(&db.pool(), &second).await, "weekly-rust-2");
    assert_eq!(slug_of(&db.pool(), &fourth).await, "weekly-rust-4");
    assert_eq!(
        assert_some!(store.find(fourth.id()).await.unwrap())
            .slug()
            .as_ref(),
        "weekly-rust-4"
    );
}

#[tokio::test]
async fn concurrent_claims_of_one_slug_get_distinct_slugs() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;

    let newsletters: Vec<Newsletter> = ["Rust!", "Rust?", "Rust.", "Rust,"]
        .iter()
        .map(|raw| draft(by, raw))
        .collect();
    let results = insert_concurrently(&store, by, &newsletters).await;

    let mut slugs: Vec<String> = results
        .into_iter()
        .map(|r| assert_ok!(r).as_ref().to_string())
        .collect();
    slugs.sort();
    assert_eq!(slugs, ["rust", "rust-2", "rust-3", "rust-4"]);
}

#[tokio::test]
async fn concurrent_claims_of_one_name_let_exactly_one_win() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;

    let newsletters: Vec<Newsletter> = ["Same", "SAME", "same"]
        .iter()
        .map(|raw| draft(by, raw))
        .collect();
    let results = insert_concurrently(&store, by, &newsletters).await;

    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for result in results.iter().filter(|r| r.is_err()) {
        assert_matches!(result, Err(SaveNewsletterError::NameTaken));
    }
}

#[tokio::test]
async fn a_restorable_deleted_newsletter_keeps_its_name() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let restorable = deleted(by, "Weekly Rust", Utc::now() - TimeDelta::days(29));
    assert_ok!(insert(&store, by, &restorable).await);

    assert_matches!(
        insert(&store, by, &draft(by, "WEEKLY RUST")).await,
        Err(SaveNewsletterError::NameTaken)
    );

    assert_eq!(status_of(&db.pool(), &restorable).await, "deleted");
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'newsletter.purged'"
        )
        .await,
        0
    );
    let found = assert_some!(store.find(restorable.id()).await.unwrap());
    assert_eq!(found.status(), NewsletterStatus::Deleted);
    assert_eq!(found.deleted(), restorable.deleted());
}

#[tokio::test]
async fn an_expired_deleted_newsletter_is_purged_when_its_name_is_claimed() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let other_admin = admin(&db, "ada@example.com").await;
    let expired = deleted(by, "Weekly Rust", Utc::now() - TimeDelta::days(31));
    assert_ok!(insert(&store, by, &expired).await);

    let claimer = draft(other_admin, "weekly RUST");
    let slug = assert_ok!(insert(&store, other_admin, &claimer).await);

    // The Slug was freed with the name.
    assert_eq!(slug.as_ref(), "weekly-rust");
    assert_eq!(status_of(&db.pool(), &expired).await, "purged");
    assert_eq!(status_of(&db.pool(), &claimer).await, "draft");
    let deleted_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM newsletters WHERE id = $1")
            .bind(expired.id().as_uuid())
            .fetch_one(&db.pool())
            .await
            .unwrap();
    assert_eq!(deleted_at, expired.deleted().map(|d| d.at));

    let purges = sqlx::query(
        "SELECT actor_account_id, resource_id, occurred_at FROM audit_events \
         WHERE action = 'newsletter.purged'",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(purges.len(), 1);
    assert_eq!(
        purges[0].get::<String, _>("resource_id"),
        expired.id().as_uuid().to_string()
    );
    assert_eq!(
        purges[0].get::<Option<Uuid>, _>("actor_account_id"),
        Some(other_admin.as_uuid())
    );
    // The purge is part of the claim, so it happened no later than the claim did.
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "SELECT occurred_at FROM audit_events WHERE action = 'newsletter.created' \
         AND resource_id = $1",
    )
    .bind(claimer.id().as_uuid().to_string())
    .fetch_one(&db.pool())
    .await
    .unwrap();
    let purged_at: DateTime<Utc> = purges[0].get("occurred_at");
    assert!(purged_at <= created_at, "{purged_at} > {created_at}");
    // Reads hide it, but the store still knows it was purged.
    assert_none!(store.find(expired.id()).await.unwrap());
    assert_eq!(
        store.find_purged_owner(expired.id()).await.unwrap(),
        Some(by)
    );
    assert_none!(store.find_purged_owner(claimer.id()).await.unwrap());
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn an_expired_deleted_newsletter_is_purged_when_its_slug_is_claimed() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let expired = deleted(by, "Weekly Rust", Utc::now() - TimeDelta::days(31));
    assert_ok!(insert(&store, by, &expired).await);

    let claimer = draft(by, "Weekly-Rust!");
    let slug = assert_ok!(insert(&store, by, &claimer).await);

    assert_eq!(slug.as_ref(), "weekly-rust");
    assert_eq!(status_of(&db.pool(), &expired).await, "purged");
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn renaming_to_the_name_of_an_expired_deleted_newsletter_purges_it() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let expired = deleted(by, "Weekly Rust", Utc::now() - TimeDelta::days(31));
    assert_ok!(insert(&store, by, &expired).await);
    let other = draft(by, "Other");
    assert_ok!(insert(&store, by, &other).await);

    let mut renamed = other.clone();
    renamed.rename(name("Weekly Rust")).unwrap();
    assert_ok!(
        store
            .update(
                &renamed,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUpdated, &renamed)
            )
            .await
    );

    assert_eq!(status_of(&db.pool(), &expired).await, "purged");
    // The Slug never changes.
    assert_eq!(slug_of(&db.pool(), &other).await, "other");
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn update_stores_the_new_state() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);

    newsletter.publish(by, Utc::now().trunc_subsecs(6)).unwrap();
    newsletter
        .describe(Description::new("New words").unwrap())
        .unwrap();
    assert_ok!(
        store
            .update(
                &newsletter,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterPublished, &newsletter)
            )
            .await
    );
    assert_eq!(
        assert_some!(store.find(newsletter.id()).await.unwrap()),
        newsletter
    );

    newsletter.delete(by, Utc::now().trunc_subsecs(6)).unwrap();
    assert_ok!(
        store
            .update(
                &newsletter,
                NewsletterStatus::Published,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterDeleted, &newsletter)
            )
            .await
    );
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found, newsletter);
    assert_eq!(found.status(), NewsletterStatus::Deleted);
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn update_refuses_a_stale_status() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);
    let mut stale = newsletter.clone();
    stale.rename(name("Renamed")).unwrap();
    let events_before = count(&db.pool(), "SELECT count(*) FROM audit_events").await;

    // The caller read it Published, but it is a Draft.
    assert_matches!(
        store
            .update(
                &stale,
                NewsletterStatus::Published,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUpdated, &stale)
            )
            .await,
        Err(UpdateNewsletterStoreError::StatusChanged)
    );

    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found.name().as_ref(), "Weekly Rust");
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events_before
    );

    // A Newsletter that is not stored at all has changed status, too.
    let unknown = draft(by, "Unknown");
    assert_matches!(
        store
            .update(
                &unknown,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUpdated, &unknown)
            )
            .await,
        Err(UpdateNewsletterStoreError::StatusChanged)
    );
}

#[tokio::test]
async fn confirming_an_image_replaces_the_current_one() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);

    let first = upload_key(&newsletter, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &newsletter,
        ImageKind::Icon,
        &first,
        TimeDelta::minutes(15),
    )
    .await;
    newsletter
        .set_image(ImageKind::Icon, Some(first.clone()))
        .unwrap();
    assert_none!(
        confirm(&store, by, &newsletter, ImageKind::Icon, &first)
            .await
            .unwrap()
    );
    assert_eq!(
        assert_some!(store.find(newsletter.id()).await.unwrap()).icon(),
        Some(&first)
    );

    let second = upload_key(&newsletter, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &newsletter,
        ImageKind::Icon,
        &second,
        TimeDelta::minutes(15),
    )
    .await;
    newsletter
        .set_image(ImageKind::Icon, Some(second.clone()))
        .unwrap();
    let replaced = confirm(&store, by, &newsletter, ImageKind::Icon, &second)
        .await
        .unwrap();

    assert_eq!(replaced, Some(first.clone()));
    let statuses: Vec<(String, String)> = sqlx::query_as(
        "SELECT object_key, status FROM newsletter_images ORDER BY created_at, object_key",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert!(statuses.contains(&(first.as_ref().to_string(), "replaced".to_string())));
    assert!(statuses.contains(&(second.as_ref().to_string(), "current".to_string())));
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found.icon(), Some(&second));
    assert_none!(found.banner());

    // The Banner is its own slot.
    let banner = upload_key(&newsletter, ImageKind::Banner);
    start_upload(
        &store,
        by,
        &newsletter,
        ImageKind::Banner,
        &banner,
        TimeDelta::minutes(15),
    )
    .await;
    newsletter
        .set_image(ImageKind::Banner, Some(banner.clone()))
        .unwrap();
    assert_none!(
        confirm(&store, by, &newsletter, ImageKind::Banner, &banner)
            .await
            .unwrap()
    );
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(
        (found.icon(), found.banner()),
        (Some(&second), Some(&banner))
    );

    // Removing clears the current one and hands back its key.
    newsletter.set_image(ImageKind::Icon, None).unwrap();
    let removed = store
        .remove_image(
            &newsletter,
            ImageKind::Icon,
            None,
            &event(by, AuditAction::NewsletterImageRemoved, &newsletter),
        )
        .await
        .unwrap();
    assert_eq!(removed, Some(second));
    assert_none!(assert_some!(store.find(newsletter.id()).await.unwrap()).icon());
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn confirming_a_foreign_or_expired_key_is_not_pending() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mine = draft(by, "Mine");
    let theirs = draft(by, "Theirs");
    assert_ok!(insert(&store, by, &mine).await);
    assert_ok!(insert(&store, by, &theirs).await);

    let foreign = upload_key(&theirs, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &theirs,
        ImageKind::Icon,
        &foreign,
        TimeDelta::minutes(15),
    )
    .await;
    let expired = upload_key(&mine, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &mine,
        ImageKind::Icon,
        &expired,
        TimeDelta::minutes(-1),
    )
    .await;
    let wrong_kind = upload_key(&mine, ImageKind::Banner);
    start_upload(
        &store,
        by,
        &mine,
        ImageKind::Banner,
        &wrong_kind,
        TimeDelta::minutes(15),
    )
    .await;

    for (kind, object_key) in [
        (ImageKind::Icon, &foreign),
        (ImageKind::Icon, &expired),
        (ImageKind::Icon, &wrong_kind),
        (ImageKind::Icon, &upload_key(&mine, ImageKind::Icon)),
    ] {
        assert_matches!(
            confirm(&store, by, &mine, kind, object_key).await,
            Err(ConfirmImageStoreError::NotPending),
            "{}",
            object_key.as_ref()
        );
    }
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM newsletter_images WHERE status = 'current'"
        )
        .await,
        0
    );

    // A confirmed key is no longer pending either.
    let ok = upload_key(&mine, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &mine,
        ImageKind::Icon,
        &ok,
        TimeDelta::minutes(15),
    )
    .await;
    assert_ok!(confirm(&store, by, &mine, ImageKind::Icon, &ok).await);
    assert_matches!(
        confirm(&store, by, &mine, ImageKind::Icon, &ok).await,
        Err(ConfirmImageStoreError::NotPending)
    );
}

#[tokio::test]
async fn images_of_a_deleted_newsletter_cannot_change() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);
    let object_key = upload_key(&newsletter, ImageKind::Icon);
    start_upload(
        &store,
        by,
        &newsletter,
        ImageKind::Icon,
        &object_key,
        TimeDelta::minutes(15),
    )
    .await;
    // The caller read it before a concurrent deletion.
    let read = newsletter.clone();
    newsletter.delete(by, Utc::now().trunc_subsecs(6)).unwrap();
    assert_ok!(
        store
            .update(
                &newsletter,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterDeleted, &newsletter)
            )
            .await
    );

    assert_matches!(
        confirm(&store, by, &read, ImageKind::Icon, &object_key).await,
        Err(ConfirmImageStoreError::StatusChanged)
    );
    assert_matches!(
        store
            .remove_image(
                &read,
                ImageKind::Icon,
                None,
                &event(by, AuditAction::NewsletterImageRemoved, &read)
            )
            .await,
        Err(ConfirmImageStoreError::StatusChanged)
    );
    let status: String = sqlx::query_scalar("SELECT status FROM newsletter_images")
        .fetch_one(&db.pool())
        .await
        .unwrap();
    assert_eq!(status, "pending");
}

#[tokio::test]
async fn published_newsletters_list_newest_first_and_paginate() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let now = Utc::now();
    // Inserted out of publication order, so neither insertion order nor name decides.
    let oldest = published(by, "B oldest", now - TimeDelta::days(3));
    let newest = published(by, "A newest", now - TimeDelta::days(1));
    let middle = published(by, "C middle", now - TimeDelta::days(2));
    let hidden_draft = draft(by, "Hidden draft");
    let hidden_deleted = {
        let mut n = published(by, "Hidden deleted", now);
        n.delete(by, now.trunc_subsecs(6)).unwrap();
        n
    };
    for newsletter in [&oldest, &newest, &middle, &hidden_draft, &hidden_deleted] {
        assert_ok!(insert(&store, by, newsletter).await);
    }

    let all = store
        .list_published(Page::new(1, 10).unwrap())
        .await
        .unwrap();
    let names: Vec<&str> = all.iter().map(|n| n.name().as_ref()).collect();
    assert_eq!(names, ["A newest", "C middle", "B oldest"]);
    assert_eq!(all[0], newest);

    let first = store
        .list_published(Page::new(1, 2).unwrap())
        .await
        .unwrap();
    let second = store
        .list_published(Page::new(2, 2).unwrap())
        .await
        .unwrap();
    let third = store
        .list_published(Page::new(3, 2).unwrap())
        .await
        .unwrap();
    assert_eq!(
        first.iter().map(|n| n.name().as_ref()).collect::<Vec<_>>(),
        ["A newest", "C middle"]
    );
    assert_eq!(
        second.iter().map(|n| n.name().as_ref()).collect::<Vec<_>>(),
        ["B oldest"]
    );
    assert!(third.is_empty());

    // Admins see every Newsletter that is not purged, newest first.
    let admins = store.list_for_admins(None).await.unwrap();
    assert_eq!(admins.len(), 5);
    assert_eq!(admins[0].name().as_ref(), "Hidden deleted");
    assert_eq!(admins[4].name().as_ref(), "B oldest");
}

#[tokio::test]
async fn published_listing_carries_the_current_images() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut newsletter = published(by, "Weekly Rust", Utc::now());
    assert_ok!(insert(&store, by, &newsletter).await);
    let object_key = upload_key(&newsletter, ImageKind::Banner);
    start_upload(
        &store,
        by,
        &newsletter,
        ImageKind::Banner,
        &object_key,
        TimeDelta::minutes(15),
    )
    .await;
    newsletter
        .set_image(ImageKind::Banner, Some(object_key.clone()))
        .unwrap();
    assert_ok!(confirm(&store, by, &newsletter, ImageKind::Banner, &object_key).await);

    let listed = store
        .list_published(Page::new(1, 10).unwrap())
        .await
        .unwrap();

    assert_eq!(listed, vec![newsletter]);
    assert_eq!(listed[0].banner(), Some(&object_key));
}

#[tokio::test]
async fn purged_newsletters_are_never_found() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut expired = published(by, "Weekly Rust", Utc::now() - TimeDelta::days(60));
    expired
        .delete(by, (Utc::now() - TimeDelta::days(40)).trunc_subsecs(6))
        .unwrap();
    assert_ok!(insert(&store, by, &expired).await);
    assert_some!(store.find(expired.id()).await.unwrap());

    assert_ok!(insert(&store, by, &draft(by, "weekly rust")).await);

    assert_eq!(status_of(&db.pool(), &expired).await, "purged");
    assert_none!(store.find(expired.id()).await.unwrap());
    let admins = store.list_for_admins(None).await.unwrap();
    assert!(admins.iter().all(|n| n.id() != expired.id()));
    assert_eq!(admins.len(), 1);
    let public = store
        .list_published(Page::new(1, 10).unwrap())
        .await
        .unwrap();
    assert!(public.is_empty());
    // Nor can one be written to.
    assert_matches!(
        store
            .update(
                &expired,
                NewsletterStatus::Deleted,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterRestored, &expired)
            )
            .await,
        Err(UpdateNewsletterStoreError::StatusChanged)
    );
}

#[tokio::test]
async fn the_database_rejects_a_deleted_newsletter_without_deleted_at() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    // The entity accepts it; only the database refuses.
    let inconsistent = Newsletter::restore_from_storage(
        jarida_lib::domain::shared::ids::NewsletterId::new(),
        name("Weekly Rust"),
        Slug::new("weekly-rust").unwrap(),
        Description::new("About it").unwrap(),
        by,
        by,
        NewsletterStatus::Deleted,
        Some(NewsletterStatus::Draft),
        None,
        None,
        None,
        None,
    );

    assert_matches!(
        insert(&store, by, &inconsistent).await,
        Err(SaveNewsletterError::Unknown(_))
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM newsletters").await,
        0
    );

    let pool = db.pool();
    let id = Uuid::new_v4();
    for (status, published, deleted, constraint) in [
        ("deleted", false, false, "newsletters_deleted_status_check"),
        ("draft", false, true, "newsletters_deleted_status_check"),
        (
            "published",
            false,
            false,
            "newsletters_published_status_check",
        ),
        ("draft", true, false, "newsletters_published_status_check"),
    ] {
        let err = sqlx::query(
            "INSERT INTO newsletters \
             (id, name, name_key, slug, description, created_by, owner_id, status, \
              status_before_delete, published_at, published_by, deleted_at, deleted_by) \
             VALUES ($1, 'n', 'n', 's', 'd', $2, $2, $3, \
                     CASE WHEN $3 IN ('deleted', 'purged') THEN 'draft' END, \
                     CASE WHEN $4 THEN now() END, CASE WHEN $4 THEN $2 END, \
                     CASE WHEN $5 THEN now() END, CASE WHEN $5 THEN $2 END)",
        )
        .bind(id)
        .bind(by.as_uuid())
        .bind(status)
        .bind(published)
        .bind(deleted)
        .execute(&pool)
        .await;
        let err = assert_err!(err, "{status} {published} {deleted}");
        assert_eq!(
            err.as_database_error().and_then(|e| e.constraint()),
            Some(constraint),
            "{status} {published} {deleted}"
        );
    }

    // A stamp is a time and an Account, or neither.
    let err = sqlx::query(
        "INSERT INTO newsletters (id, name, name_key, slug, description, created_by, owner_id, \
         status, published_at) VALUES ($1, 'n', 'n', 's', 'd', $2, $2, 'published', now())",
    )
    .bind(id)
    .bind(by.as_uuid())
    .execute(&pool)
    .await;
    assert_eq!(
        assert_err!(err)
            .as_database_error()
            .and_then(|e| e.constraint()),
        Some("newsletters_published_stamp_check")
    );
}

#[tokio::test]
async fn a_purged_newsletter_keeps_its_deleted_at() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let expired = deleted(by, "Weekly Rust", Utc::now() - TimeDelta::days(31));
    assert_ok!(insert(&store, by, &expired).await);
    assert_ok!(insert(&store, by, &draft(by, "Weekly Rust")).await);

    let err =
        sqlx::query("UPDATE newsletters SET deleted_at = NULL, deleted_by = NULL WHERE id = $1")
            .bind(expired.id().as_uuid())
            .execute(&db.pool())
            .await;

    assert_eq!(
        assert_err!(err)
            .as_database_error()
            .and_then(|e| e.constraint()),
        Some("newsletters_deleted_status_check")
    );
}

/// How long a test waits for a backend to block on a row lock before failing.
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Starts deleting `newsletter` on the owner pool the way the datastore does (its row locked
/// `FOR NO KEY UPDATE`, then updated, with its Audit Event first) and leaves the transaction open.
async fn begin_delete(
    db: &TestDb,
    by: AccountId,
    newsletter: &Newsletter,
) -> Transaction<'static, Postgres> {
    let id = newsletter.id().as_uuid();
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
         VALUES ($1, now(), 'account', $2, 'newsletter.deleted', 'newsletter', $3::text)",
    )
    .bind(Uuid::new_v4())
    .bind(by.as_uuid())
    .bind(id)
    .execute(&mut *tx)
    .await
    .expect("Failed to record the audit event.");
    sqlx::query("SELECT id FROM newsletters WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("Failed to lock the newsletter.");
    sqlx::query(
        "UPDATE newsletters \
         SET status = 'deleted', status_before_delete = status, deleted_at = now(), \
         deleted_by = $2, updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(by.as_uuid())
    .execute(&mut *tx)
    .await
    .expect("Failed to delete the newsletter.");
    tx
}

/// An upload start waits for an uncommitted Delete of its Newsletter, then is refused as Deleted
/// and leaves no `pending` row. The foreign key alone takes `FOR KEY SHARE`, which does not wait
/// for a Delete's `FOR NO KEY UPDATE`: without the adapter's `FOR SHARE` this would store the row.
#[tokio::test]
async fn an_upload_start_waits_for_an_in_flight_delete_and_is_then_refused() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);
    let deleting = begin_delete(&db, by, &newsletter).await;

    let object_key = upload_key(&newsletter, ImageKind::Icon);
    let starting = tokio::spawn({
        let store = store.clone();
        let newsletter = newsletter.clone();
        let object_key = object_key.clone();
        async move {
            store
                .start_image_upload(
                    &newsletter,
                    ImageKind::Icon,
                    &object_key,
                    Utc::now() + TimeDelta::minutes(15),
                    None,
                    &event(by, AuditAction::NewsletterImageUploadStarted, &newsletter),
                )
                .await
        }
    });
    wait_until_blocked(&db, "FROM newsletters WHERE id = $1 FOR", &starting).await;

    deleting
        .commit()
        .await
        .expect("Failed to commit the delete.");

    assert_matches!(
        starting.await.expect("the upload task panicked"),
        Err(StartImageUploadStoreError::Deleted)
    );
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM newsletter_images").await,
        0
    );
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'newsletter.image_upload_started'"
        )
        .await,
        0
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

fn subscription_store(db: &TestDb) -> SubscriptionDatastore {
    SubscriptionDatastore::new(
        PostgresClient::new(&db.db_settings()).expect("Failed to build a client"),
    )
}

fn reader(raw_email: &str) -> Subscriber {
    Subscriber::new(
        SubscriberName::new("A Reader").unwrap(),
        EmailAddress::new(raw_email).unwrap(),
    )
}

/// Stores a Pending Subscription of `subscriber` to `newsletter`.
async fn subscribe(db: &TestDb, subscriber: &Subscriber, newsletter: &Newsletter) -> Subscription {
    subscribe_after(db, subscriber, newsletter, 0).await
}

/// As [subscribe], for a Subscriber who was sent `sent` Confirmation Requests so far.
async fn subscribe_after(
    db: &TestDb,
    subscriber: &Subscriber,
    newsletter: &Newsletter,
    sent: usize,
) -> Subscription {
    let subscription = Subscription::pending(subscriber.clone(), *newsletter.id());
    assert_ok!(
        subscription_store(db)
            .insert_subscription(
                &subscription,
                &ConfirmationToken::generate(),
                None,
                sent,
                &AuditEvent::now(
                    Actor::Subscriber(*subscriber.id()),
                    AuditAction::SubscriptionRequested,
                    Resource::subscription(subscription.id()),
                ),
                &confirmation_request(&subscription, &ConfirmationToken::generate())
            )
            .await
    );
    subscription
}

async fn confirm_subscription(db: &TestDb, subscription: &Subscription) {
    let mut confirmed = subscription.clone();
    confirmed
        .confirm(&Utc::now(), &ConfirmationWindow::from_hours(24).unwrap())
        .unwrap();
    assert_ok!(
        subscription_store(db)
            .update_subscription_status(
                &confirmed,
                &AuditEvent::now(
                    Actor::Subscriber(*subscription.subscriber().id()),
                    AuditAction::SubscriptionConfirmed,
                    Resource::subscription(subscription.id()),
                )
            )
            .await
    );
}

async fn end_subscription(db: &TestDb, subscription: &Subscription, status: SubscriptionStatus) {
    let mut ended = subscription.clone();
    ended.end(status, Utc::now()).unwrap();
    let (actor, action) = match status {
        SubscriptionStatus::Removed => (
            Actor::Cli {
                os_user: "ops".to_string(),
            },
            AuditAction::SubscriptionRemoved,
        ),
        _ => (
            Actor::Subscriber(*subscription.subscriber().id()),
            AuditAction::SubscriptionUnsubscribed,
        ),
    };
    let event = AuditEvent::now(actor, action, Resource::subscription(subscription.id()));
    assert_matches!(
        subscription_store(db)
            .end_subscription(&ended, &event)
            .await,
        Ok(EndOutcome::Ended)
    );
}

/// (status, ended_at) of a stored Subscription.
async fn subscription_state(
    db: &TestDb,
    subscription: &Subscription,
) -> (String, Option<DateTime<Utc>>) {
    let row = sqlx::query("SELECT status, ended_at FROM subscriptions WHERE id = $1")
        .bind(subscription.id().as_uuid())
        .fetch_one(&db.pool())
        .await
        .unwrap();
    (row.get("status"), row.get("ended_at"))
}

/// Deletes `newsletter`, which is stored Published, more than 30 days ago, so a claim of its name
/// purges it.
async fn delete_long_ago(store: &NewsletterDatastore, by: AccountId, newsletter: &mut Newsletter) {
    newsletter
        .delete(by, (Utc::now() - TimeDelta::days(31)).trunc_subsecs(6))
        .unwrap();
    assert_ok!(
        store
            .update(
                newsletter,
                NewsletterStatus::Published,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterDeleted, newsletter)
            )
            .await
    );
}

/// Purging closes the Pending and Confirmed Subscriptions in the claim's transaction. Ended ones
/// keep their status and `ended_at`, and the `newsletter.purged` event counts what closed.
#[tokio::test]
async fn purging_closes_pending_and_confirmed_subscriptions() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut old = published(by, "Weekly Rust", Utc::now() - TimeDelta::days(40));
    assert_ok!(insert(&store, by, &old).await);
    let pending = subscribe(&db, &reader("pending@example.com"), &old).await;
    let confirmed = subscribe(&db, &reader("confirmed@example.com"), &old).await;
    confirm_subscription(&db, &confirmed).await;
    let unsubscribed = subscribe(&db, &reader("unsubscribed@example.com"), &old).await;
    end_subscription(&db, &unsubscribed, SubscriptionStatus::Unsubscribed).await;
    let removed = subscribe(&db, &reader("removed@example.com"), &old).await;
    end_subscription(&db, &removed, SubscriptionStatus::Removed).await;
    let unsubscribed_before = subscription_state(&db, &unsubscribed).await;
    let removed_before = subscription_state(&db, &removed).await;
    assert_some!(unsubscribed_before.1);

    delete_long_ago(&store, by, &mut old).await;
    assert_ok!(insert(&store, by, &draft(by, "weekly RUST")).await);

    assert_eq!(status_of(&db.pool(), &old).await, "purged");
    for closed in [&pending, &confirmed] {
        let (status, ended_at) = subscription_state(&db, closed).await;
        assert_eq!(status, "closed");
        assert_some!(ended_at);
    }
    assert_eq!(
        subscription_state(&db, &unsubscribed).await,
        unsubscribed_before
    );
    assert_eq!(subscription_state(&db, &removed).await, removed_before);
    let details: Vec<String> = sqlx::query_scalar(
        "SELECT details::text FROM audit_events WHERE action = 'newsletter.purged'",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap();
    assert_eq!(details.len(), 1);
    let details: serde_json::Value = serde_json::from_str(&details[0]).unwrap();
    assert_eq!(details["closed_subscriptions"], "2");
    assert_no_unmatched_changes(&db.pool()).await;
}

/// A purge of a Newsletter with no live Subscriptions still records the count, 0.
#[tokio::test]
async fn purging_a_newsletter_without_subscriptions_records_zero_closed() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut old = published(by, "Weekly Rust", Utc::now() - TimeDelta::days(40));
    assert_ok!(insert(&store, by, &old).await);
    delete_long_ago(&store, by, &mut old).await;
    assert_ok!(insert(&store, by, &draft(by, "weekly rust")).await);

    let details: String = sqlx::query_scalar(
        "SELECT details::text FROM audit_events WHERE action = 'newsletter.purged'",
    )
    .fetch_one(&db.pool())
    .await
    .unwrap();
    let details: serde_json::Value = serde_json::from_str(&details).unwrap();
    assert_eq!(details["closed_subscriptions"], "0");
    assert_no_unmatched_changes(&db.pool()).await;
}

/// The Subscriber of a purged Newsletter can subscribe, with the same email address, to the new
/// Newsletter that took its name.
#[tokio::test]
async fn a_purged_newsletters_subscriber_can_subscribe_to_a_new_newsletter_with_the_same_name() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut old = published(by, "Weekly Rust", Utc::now() - TimeDelta::days(40));
    assert_ok!(insert(&store, by, &old).await);
    let first = subscribe(&db, &reader("reader@example.com"), &old).await;
    delete_long_ago(&store, by, &mut old).await;

    let mut new = draft(by, "weekly RUST");
    assert_ok!(insert(&store, by, &new).await);
    new.publish(by, Utc::now().trunc_subsecs(6)).unwrap();
    assert_ok!(
        store
            .update(
                &new,
                NewsletterStatus::Draft,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterPublished, &new)
            )
            .await
    );
    assert_eq!(status_of(&db.pool(), &old).await, "purged");
    assert_eq!(subscription_state(&db, &first).await.0, "closed");

    let second = subscribe_after(&db, first.subscriber(), &new, 1).await;

    assert_eq!(subscription_state(&db, &second).await.0, "pending");
    assert_eq!(subscription_state(&db, &first).await.0, "closed");
    assert_no_unmatched_changes(&db.pool()).await;
}

/// An Unsubscribe that reaches the Newsletter while a real purge is in flight waits for it, then
/// finds the Subscription Closed: it ends once, as `closed`, and records no
/// `subscription.unsubscribed`. A blocker holds the Subscription's row so the claim stops inside
/// purge, holding the Newsletter's lock.
#[tokio::test]
async fn an_unsubscribe_racing_a_purge_ends_once() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut old = published(by, "Weekly Rust", Utc::now() - TimeDelta::days(40));
    assert_ok!(insert(&store, by, &old).await);
    let pending = subscribe(&db, &reader("reader@example.com"), &old).await;
    delete_long_ago(&store, by, &mut old).await;

    let mut blocker = db
        .pool()
        .begin()
        .await
        .expect("Failed to start a transaction.");
    sqlx::query("SELECT id FROM subscriptions WHERE id = $1 FOR UPDATE")
        .bind(pending.id().as_uuid())
        .execute(&mut *blocker)
        .await
        .expect("Failed to lock the subscription.");

    let claimer = draft(by, "weekly RUST");
    let claim = tokio::spawn({
        let store = store.clone();
        let claimer = claimer.clone();
        async move { insert(&store, by, &claimer).await }
    });
    wait_until_blocked(&db, "FROM subscriptions", &claim).await;

    let mut unsubscribing = pending.clone();
    unsubscribing
        .end(SubscriptionStatus::Unsubscribed, Utc::now())
        .unwrap();
    let ending = tokio::spawn({
        let store = subscription_store(&db);
        let unsubscribing = unsubscribing.clone();
        async move {
            store
                .end_subscription(
                    &unsubscribing,
                    &AuditEvent::now(
                        Actor::Subscriber(*unsubscribing.subscriber().id()),
                        AuditAction::SubscriptionUnsubscribed,
                        Resource::subscription(unsubscribing.id()),
                    ),
                )
                .await
        }
    });
    wait_until_blocked(&db, "FROM newsletters WHERE id = $1 FOR", &ending).await;

    blocker
        .rollback()
        .await
        .expect("Failed to release the lock.");

    assert_ok!(claim.await.expect("the claim task panicked"));
    assert_matches!(
        ending.await.expect("the ending task panicked"),
        Ok(EndOutcome::AlreadyEnded(SubscriptionStatus::Closed, _))
    );
    assert_eq!(status_of(&db.pool(), &old).await, "purged");
    assert_eq!(subscription_state(&db, &pending).await.0, "closed");
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'subscription.unsubscribed'"
        )
        .await,
        0
    );
    let details: String = sqlx::query_scalar(
        "SELECT details::text FROM audit_events WHERE action = 'newsletter.purged'",
    )
    .fetch_one(&db.pool())
    .await
    .unwrap();
    let details: serde_json::Value = serde_json::from_str(&details).unwrap();
    assert_eq!(details["closed_subscriptions"], "1");
    assert_no_unmatched_changes(&db.pool()).await;
}

// The purge worker's steps.

/// Takes one purge step as the worker does, Closing at most `chunk_size` Subscriptions.
async fn purge_step(store: &NewsletterDatastore, chunk_size: u32) -> Option<PurgeStep> {
    store
        .purge_next(
            &PURGE_ACTOR,
            purgeable_before(),
            NonZeroU32::new(chunk_size).unwrap(),
        )
        .await
        .expect("Failed to take a purge step")
}

/// (action, actor_kind, actor_detail, closed_subscriptions) of the purge's Audit Events.
async fn purge_events(db: &TestDb) -> Vec<(String, String, Option<String>, String)> {
    sqlx::query_as(
        "SELECT action, actor_kind, actor_detail, details ->> 'closed_subscriptions' \
         FROM audit_events \
         WHERE action IN ('newsletter.purged', 'newsletter.subscriptions_closed') \
         ORDER BY occurred_at",
    )
    .fetch_all(&db.pool())
    .await
    .unwrap()
}

/// The worker purges a Newsletter past its Restore Window with no claim of its name, and Closes its
/// Pending and Confirmed Subscriptions. Every other Newsletter and Subscription is left alone, and
/// no email is owed for it.
#[tokio::test]
async fn a_purge_step_touches_only_the_permanently_deleted_newsletter() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let at = Utc::now() - TimeDelta::days(40);
    let mut old = published(by, "Weekly Rust", at);
    let mut restorable = published(by, "Weekly Go", at);
    let mut unpublished = published(by, "Weekly Zig", at);
    let live = published(by, "Weekly C", at);
    for newsletter in [&old, &restorable, &unpublished, &live] {
        assert_ok!(insert(&store, by, newsletter).await);
    }
    let pending = subscribe(&db, &reader("pending@example.com"), &old).await;
    let confirmed = subscribe(&db, &reader("confirmed@example.com"), &old).await;
    confirm_subscription(&db, &confirmed).await;
    let unsubscribed = subscribe(&db, &reader("unsubscribed@example.com"), &old).await;
    end_subscription(&db, &unsubscribed, SubscriptionStatus::Unsubscribed).await;
    let unsubscribed_before = subscription_state(&db, &unsubscribed).await;
    let mut kept = Vec::new();
    for (n, newsletter) in [&restorable, &unpublished, &live].into_iter().enumerate() {
        let kept_one = subscribe(&db, &reader(&format!("kept{n}@example.com")), newsletter).await;
        confirm_subscription(&db, &kept_one).await;
        kept.push(kept_one);
    }

    delete_long_ago(&store, by, &mut old).await;
    restorable
        .delete(by, (Utc::now() - TimeDelta::days(29)).trunc_subsecs(6))
        .unwrap();
    unpublished.unpublish().unwrap();
    for (newsletter, action) in [
        (&restorable, AuditAction::NewsletterDeleted),
        (&unpublished, AuditAction::NewsletterUnpublished),
    ] {
        assert_ok!(
            store
                .update(
                    newsletter,
                    NewsletterStatus::Published,
                    None,
                    purgeable_before(),
                    &event(by, action, newsletter)
                )
                .await
        );
    }
    let emails = count(&db.pool(), "SELECT count(*) FROM outbox_messages").await;

    assert_eq!(
        purge_step(&store, 10).await,
        Some(PurgeStep {
            newsletter_id: *old.id(),
            purged: true,
            closed_subscriptions: 2,
        })
    );
    assert_none!(purge_step(&store, 10).await);

    assert_eq!(status_of(&db.pool(), &old).await, "purged");
    for closed in [&pending, &confirmed] {
        let (status, ended_at) = subscription_state(&db, closed).await;
        assert_eq!(status, "closed");
        assert_some!(ended_at);
    }
    assert_eq!(
        subscription_state(&db, &unsubscribed).await,
        unsubscribed_before
    );
    assert_eq!(status_of(&db.pool(), &restorable).await, "deleted");
    assert_eq!(status_of(&db.pool(), &unpublished).await, "unpublished");
    assert_eq!(status_of(&db.pool(), &live).await, "published");
    for kept in &kept {
        assert_eq!(
            subscription_state(&db, kept).await,
            ("confirmed".to_string(), None)
        );
    }
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM outbox_messages").await,
        emails
    );
    assert_eq!(
        purge_events(&db).await,
        [(
            "newsletter.purged".to_string(),
            "system".to_string(),
            Some("newsletter_purge".to_string()),
            "2".to_string()
        )]
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

/// A long list closes over several transactions. The Newsletter is purged in the first, so one that
/// stops halfway cannot be Restored with part of its list, and later steps finish it before any
/// other Newsletter.
#[tokio::test]
async fn a_purge_that_stopped_halfway_is_finished_first() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let at = Utc::now() - TimeDelta::days(40);
    let mut first = published(by, "Weekly Rust", at);
    let mut second = published(by, "Weekly Go", at);
    for newsletter in [&first, &second] {
        assert_ok!(insert(&store, by, newsletter).await);
    }
    for n in 0..5 {
        subscribe(&db, &reader(&format!("reader{n}@example.com")), &first).await;
    }
    delete_long_ago(&store, by, &mut first).await;
    delete_long_ago(&store, by, &mut second).await;

    let step = |newsletter: &Newsletter, purged, closed_subscriptions| {
        Some(PurgeStep {
            newsletter_id: *newsletter.id(),
            purged,
            closed_subscriptions,
        })
    };
    assert_eq!(purge_step(&store, 2).await, step(&first, true, 2));
    assert_eq!(status_of(&db.pool(), &first).await, "purged");
    assert_eq!(purge_step(&store, 2).await, step(&first, false, 2));
    assert_eq!(purge_step(&store, 2).await, step(&first, false, 1));
    assert_eq!(purge_step(&store, 2).await, step(&second, true, 0));
    assert_none!(purge_step(&store, 2).await);

    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM subscriptions WHERE status = 'closed'"
        )
        .await,
        5
    );
    let events: Vec<_> = purge_events(&db)
        .await
        .into_iter()
        .map(|(action, _, _, closed)| (action, closed))
        .collect();
    assert_eq!(
        events,
        [
            ("newsletter.purged", "2"),
            ("newsletter.subscriptions_closed", "2"),
            ("newsletter.subscriptions_closed", "1"),
            ("newsletter.purged", "0"),
        ]
        .map(|(action, closed)| (action.to_string(), closed.to_string()))
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

/// A step never waits for a Newsletter another transaction holds, such as another worker's step or
/// a Restore in flight: it takes the next one. A Restore that wins keeps its Subscriptions.
#[tokio::test]
async fn a_purge_step_skips_a_locked_newsletter() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let at = Utc::now() - TimeDelta::days(40);
    let mut held = published(by, "Weekly Rust", at);
    let mut free = published(by, "Weekly Go", at);
    for newsletter in [&held, &free] {
        assert_ok!(insert(&store, by, newsletter).await);
    }
    let kept = subscribe(&db, &reader("reader@example.com"), &held).await;
    delete_long_ago(&store, by, &mut held).await;
    delete_long_ago(&store, by, &mut free).await;

    let mut restore = db.pool().begin().await.unwrap();
    sqlx::query("SELECT set_config('jarida.actor', 'migration:test', true)")
        .execute(&mut *restore)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE newsletters SET status = 'published', status_before_delete = NULL, \
         deleted_at = NULL, deleted_by = NULL WHERE id = $1",
    )
    .bind(held.id().as_uuid())
    .execute(&mut *restore)
    .await
    .unwrap();

    let step = tokio::time::timeout(Duration::from_secs(5), purge_step(&store, 10))
        .await
        .expect("the step waited for the locked newsletter");
    assert_eq!(step.map(|step| step.newsletter_id), Some(*free.id()));
    assert_none!(purge_step(&store, 10).await);

    restore.commit().await.unwrap();
    assert_none!(purge_step(&store, 10).await);
    assert_eq!(status_of(&db.pool(), &held).await, "published");
    assert_eq!(subscription_state(&db, &kept).await.0, "pending");
}

/// Two workers at once Close every Subscription once between them.
#[tokio::test]
async fn concurrent_purge_workers_close_each_subscription_once() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    for n in 0..3 {
        let mut newsletter =
            published(by, &format!("Weekly {n}"), Utc::now() - TimeDelta::days(40));
        assert_ok!(insert(&store, by, &newsletter).await);
        for r in 0..4 {
            subscribe(
                &db,
                &reader(&format!("reader{n}-{r}@example.com")),
                &newsletter,
            )
            .await;
        }
        delete_long_ago(&store, by, &mut newsletter).await;
    }

    let drain = || {
        let store = store.clone();
        async move {
            let mut closed = 0;
            while let Some(step) = purge_step(&store, 1).await {
                closed += step.closed_subscriptions;
            }
            closed
        }
    };
    let (a, b) = tokio::join!(tokio::spawn(drain()), tokio::spawn(drain()));
    // A worker stops when the other holds all that is left, so the next run picks up any remainder.
    let rest = drain().await;

    assert_eq!(a.unwrap() + b.unwrap() + rest, 12);
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM subscriptions WHERE status = 'closed'"
        )
        .await,
        12
    );
    assert_eq!(
        count(
            &db.pool(),
            "SELECT count(*) FROM audit_events WHERE action = 'newsletter.purged'"
        )
        .await,
        3
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

// Owners, Unpublished and the migration that adds them.

/// The migration under test, read from the file so the test runs what operators run.
const OWNERS_MIGRATION: &str =
    include_str!("../../../migrations/20261125100000_newsletter_owners_and_unpublish.sql");

/// Puts `newsletters` back in the shape it had before [OWNERS_MIGRATION], on the owner pool, so a
/// test can store rows of that shape and then migrate them.
async fn revert_owners_migration(pool: &PgPool) {
    for sql in [
        "ALTER TABLE newsletters DROP COLUMN owner_id",
        "ALTER TABLE newsletters DROP COLUMN status_before_delete",
        "ALTER TABLE newsletters DROP CONSTRAINT IF EXISTS newsletters_unpublished_status_check",
        "ALTER TABLE newsletters DROP CONSTRAINT newsletters_status_check",
        "ALTER TABLE newsletters ADD CONSTRAINT newsletters_status_check \
         CHECK (status IN ('draft', 'published', 'deleted', 'purged'))",
    ] {
        sqlx::query(sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("Failed to revert the migration at `{sql}`: {e}"));
    }
}

/// Stores a Newsletter in the old shape (no owner, no restore target), as a migration would find
/// it: `published` and `deleted` say which stamps it has.
async fn insert_old_newsletter(
    pool: &PgPool,
    by: AccountId,
    raw_name: &str,
    status: &str,
    published: bool,
    deleted: bool,
) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('jarida.actor', 'migration:test-old-shape', true)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO newsletters \
         (id, name, name_key, slug, description, created_by, status, \
          published_at, published_by, deleted_at, deleted_by) \
         VALUES ($1, $2, $2, lower(replace($2, ' ', '-')), 'd', $3, $4, \
                 CASE WHEN $5 THEN now() END, CASE WHEN $5 THEN $3 END, \
                 CASE WHEN $6 THEN now() END, CASE WHEN $6 THEN $3 END)",
    )
    .bind(Uuid::new_v4())
    .bind(raw_name)
    .bind(by.as_uuid())
    .bind(status)
    .bind(published)
    .bind(deleted)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn run_owners_migration(pool: &PgPool) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql(OWNERS_MIGRATION)
        .execute(&mut *tx)
        .await
        .expect("Failed to run the migration");
    tx.commit().await.unwrap();
}

/// (owner_id, created_by, status_before_delete) of the stored Newsletter called `raw_name`.
async fn owner_row(pool: &PgPool, raw_name: &str) -> (Uuid, Uuid, Option<String>) {
    let row = sqlx::query(
        "SELECT owner_id, created_by, status_before_delete FROM newsletters WHERE name = $1",
    )
    .bind(raw_name)
    .fetch_one(pool)
    .await
    .unwrap();
    (
        row.get("owner_id"),
        row.get("created_by"),
        row.get("status_before_delete"),
    )
}

#[tokio::test]
async fn owners_are_backfilled_from_created_by() {
    let db = spawn_db().await;
    let pool = db.pool();
    let ursula = admin(&db, "ursula@example.com").await;
    let octavia = admin(&db, "octavia@example.com").await;
    revert_owners_migration(&pool).await;
    insert_old_newsletter(&pool, ursula, "Ursulas", "draft", false, false).await;
    insert_old_newsletter(&pool, octavia, "Octavias", "published", true, false).await;

    run_owners_migration(&pool).await;

    for (raw_name, creator) in [("Ursulas", ursula), ("Octavias", octavia)] {
        let (owner, created_by, before_delete) = owner_row(&pool, raw_name).await;
        assert_eq!(owner, creator.as_uuid(), "{raw_name}");
        assert_eq!(created_by, creator.as_uuid(), "{raw_name}");
        assert_none!(before_delete);
    }
    // The column is NOT NULL and indexed, and the stored Newsletters load through the adapter.
    let err = sqlx::query("UPDATE newsletters SET owner_id = NULL")
        .execute(&pool)
        .await;
    assert!(
        assert_err!(err)
            .as_database_error()
            .is_some_and(|e| e.code().as_deref() == Some("23502"))
    );
    let found = store(&db)
        .list_for_admins(Some(&octavia))
        .await
        .expect("Failed to list");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].owner_id(), &octavia);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM pg_indexes \
             WHERE tablename = 'newsletters' AND indexname = 'newsletters_owner_id_idx'"
        )
        .await,
        1
    );
    assert_no_unmatched_changes(&pool).await;
}

#[tokio::test]
async fn existing_deleted_rows_keep_their_restore_target() {
    let db = spawn_db().await;
    let pool = db.pool();
    let by = admin(&db, "ursula@example.com").await;
    revert_owners_migration(&pool).await;
    insert_old_newsletter(&pool, by, "Was Published", "deleted", true, true).await;
    insert_old_newsletter(&pool, by, "Was Draft", "deleted", false, true).await;
    insert_old_newsletter(&pool, by, "Gone Published", "purged", true, true).await;
    insert_old_newsletter(&pool, by, "Gone Draft", "purged", false, true).await;
    insert_old_newsletter(&pool, by, "Live", "published", true, false).await;

    run_owners_migration(&pool).await;

    for (raw_name, expected) in [
        ("Was Published", Some("published")),
        ("Was Draft", Some("draft")),
        ("Gone Published", Some("published")),
        ("Gone Draft", Some("draft")),
        ("Live", None),
    ] {
        let (_, _, before_delete) = owner_row(&pool, raw_name).await;
        assert_eq!(before_delete.as_deref(), expected, "{raw_name}");
    }
    // The adapter restores a migrated Deleted Newsletter to what it was.
    let id = id_of_name(&pool, "Was Published").await;
    let found = assert_some!(
        store(&db)
            .find(&jarida_lib::domain::shared::ids::NewsletterId::from(id))
            .await
            .unwrap()
    );
    assert_eq!(found.restores_to(), NewsletterStatus::Published);
    assert_no_unmatched_changes(&pool).await;
}

async fn id_of_name(pool: &PgPool, raw_name: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM newsletters WHERE name = $1")
        .bind(raw_name)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_database_refuses_status_before_delete_on_a_live_row() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    assert_ok!(insert(&store, by, &draft(by, "Weekly Rust")).await);
    let pool = db.pool();

    // (status, published, deleted, status_before_delete, constraint)
    for (status, published, deleted, before_delete, constraint) in [
        (
            "draft",
            false,
            false,
            Some("draft"),
            "newsletters_status_before_delete_check",
        ),
        (
            "published",
            true,
            false,
            Some("published"),
            "newsletters_status_before_delete_check",
        ),
        (
            "unpublished",
            true,
            false,
            Some("published"),
            "newsletters_status_before_delete_check",
        ),
        (
            "deleted",
            true,
            true,
            None,
            "newsletters_status_before_delete_check",
        ),
        (
            "purged",
            true,
            true,
            None,
            "newsletters_status_before_delete_check",
        ),
        // A Newsletter is never deleted from Deleted.
        (
            "deleted",
            true,
            true,
            Some("deleted"),
            "newsletters_status_before_delete_check",
        ),
        // An Unpublished Newsletter has been Published.
        (
            "unpublished",
            false,
            false,
            None,
            "newsletters_unpublished_status_check",
        ),
    ] {
        let err = sqlx::query(
            "INSERT INTO newsletters \
             (id, name, name_key, slug, description, created_by, owner_id, status, \
              status_before_delete, published_at, published_by, deleted_at, deleted_by) \
             VALUES ($1, 'n', 'n', 's', 'd', $2, $2, $3, $4, \
                     CASE WHEN $5 THEN now() END, CASE WHEN $5 THEN $2 END, \
                     CASE WHEN $6 THEN now() END, CASE WHEN $6 THEN $2 END)",
        )
        .bind(Uuid::new_v4())
        .bind(by.as_uuid())
        .bind(status)
        .bind(before_delete)
        .bind(published)
        .bind(deleted)
        .execute(&pool)
        .await;
        let err = assert_err!(err, "{status} {before_delete:?}");
        assert_eq!(
            err.as_database_error().and_then(|e| e.constraint()),
            Some(constraint),
            "{status} {before_delete:?}"
        );
    }

    // An unknown status is still refused, and an owner must be an Account.
    let err = sqlx::query(
        "INSERT INTO newsletters (id, name, name_key, slug, description, created_by, owner_id, \
         status) VALUES ($1, 'n', 'n', 's', 'd', $2, $3, 'draft')",
    )
    .bind(Uuid::new_v4())
    .bind(by.as_uuid())
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await;
    assert!(
        assert_err!(err)
            .as_database_error()
            .is_some_and(|e| e.is_foreign_key_violation())
    );
    assert_no_unmatched_changes(&pool).await;
}

#[tokio::test]
async fn owner_and_unpublished_state_round_trip_through_the_adapter() {
    let db = spawn_db().await;
    let store = store(&db);
    let creator = admin(&db, "ursula@example.com").await;
    let owner = admin(&db, "octavia@example.com").await;
    let mut newsletter = Newsletter::restore_from_storage(
        jarida_lib::domain::shared::ids::NewsletterId::new(),
        name("Weekly Rust"),
        Slug::new("weekly-rust").unwrap(),
        Description::new("About it").unwrap(),
        creator,
        owner,
        NewsletterStatus::Draft,
        None,
        None,
        None,
        None,
        None,
    );
    assert_ok!(insert(&store, creator, &newsletter).await);
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found, newsletter);
    assert_eq!(found.owner_id(), &owner);
    assert_eq!(found.created_by(), &creator);

    let update = |newsletter: &Newsletter, read: NewsletterStatus, action: AuditAction| {
        let store = store.clone();
        let newsletter = newsletter.clone();
        async move {
            store
                .update(
                    &newsletter,
                    read,
                    None,
                    purgeable_before(),
                    &event(creator, action, &newsletter),
                )
                .await
        }
    };
    let now = || Utc::now().trunc_subsecs(6);

    newsletter.publish(creator, now()).unwrap();
    assert_ok!(
        update(
            &newsletter,
            NewsletterStatus::Draft,
            AuditAction::NewsletterPublished
        )
        .await
    );
    newsletter.unpublish().unwrap();
    assert_ok!(
        update(
            &newsletter,
            NewsletterStatus::Published,
            AuditAction::NewsletterUnpublished
        )
        .await
    );
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found, newsletter);
    assert_eq!(found.status(), NewsletterStatus::Unpublished);
    assert_eq!(status_of(&db.pool(), &newsletter).await, "unpublished");

    // Deleted from Unpublished, it returns to Unpublished.
    newsletter.delete(creator, now()).unwrap();
    assert_ok!(
        update(
            &newsletter,
            NewsletterStatus::Unpublished,
            AuditAction::NewsletterDeleted
        )
        .await
    );
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found, newsletter);
    assert_eq!(
        found.status_before_delete(),
        Some(NewsletterStatus::Unpublished)
    );
    newsletter
        .restore(now(), &RestoreWindow::from_days(30).unwrap())
        .unwrap();
    assert_ok!(
        update(
            &newsletter,
            NewsletterStatus::Deleted,
            AuditAction::NewsletterRestored
        )
        .await
    );
    let found = assert_some!(store.find(newsletter.id()).await.unwrap());
    assert_eq!(found, newsletter);
    assert_eq!(found.status(), NewsletterStatus::Unpublished);
    assert_none!(found.status_before_delete());

    // The owner never changes on its own.
    assert_eq!(found.owner_id(), &owner);
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn an_unpublished_newsletter_is_hidden_from_public_reads() {
    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let kept = published(by, "Kept", Utc::now() - TimeDelta::hours(2));
    let mut hidden = published(by, "Hidden", Utc::now() - TimeDelta::hours(1));
    for newsletter in [&kept, &hidden] {
        assert_ok!(insert(&store, by, newsletter).await);
    }

    hidden.unpublish().unwrap();
    assert_ok!(
        store
            .update(
                &hidden,
                NewsletterStatus::Published,
                None,
                purgeable_before(),
                &event(by, AuditAction::NewsletterUnpublished, &hidden)
            )
            .await
    );

    let listed = store
        .list_published(Page::new(1, 10).unwrap())
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id(), kept.id());
    // The adapter still finds it for its owner and for staff, as Unpublished.
    let found = assert_some!(store.find(hidden.id()).await.unwrap());
    assert_eq!(found.status(), NewsletterStatus::Unpublished);
    assert_eq!(
        store.list_for_admins(None).await.unwrap().len(),
        2,
        "staff list every live Newsletter"
    );
    assert_no_unmatched_changes(&db.pool()).await;
}

#[tokio::test]
async fn a_publisher_lists_only_their_own() {
    let db = spawn_db().await;
    let store = store(&db);
    let ursula = admin(&db, "ursula@example.com").await;
    let octavia = admin(&db, "octavia@example.com").await;
    let mine = draft(ursula, "Mine");
    let also_mine = published(ursula, "Also Mine", Utc::now());
    let theirs = draft(octavia, "Theirs");
    // Created by one Account, owned by another: listed for the owner only.
    let handed_over = Newsletter::restore_from_storage(
        jarida_lib::domain::shared::ids::NewsletterId::new(),
        name("Handed Over"),
        Slug::new("handed-over").unwrap(),
        Description::new("About it").unwrap(),
        octavia,
        ursula,
        NewsletterStatus::Draft,
        None,
        None,
        None,
        None,
        None,
    );
    for (by, newsletter) in [
        (ursula, &mine),
        (ursula, &also_mine),
        (octavia, &theirs),
        (octavia, &handed_over),
    ] {
        assert_ok!(insert(&store, by, newsletter).await);
    }

    let names = |newsletters: Vec<Newsletter>| {
        let mut names: Vec<String> = newsletters
            .iter()
            .map(|n| n.name().as_ref().to_string())
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        names(store.list_for_admins(Some(&ursula)).await.unwrap()),
        ["Also Mine", "Handed Over", "Mine"]
    );
    assert_eq!(
        names(store.list_for_admins(Some(&octavia)).await.unwrap()),
        ["Theirs"]
    );
    assert_eq!(store.list_for_admins(None).await.unwrap().len(), 4);
    assert_no_unmatched_changes(&db.pool()).await;
}

/// Until the Publisher Profile exists (Task 6) there is no standing to confirm, so a write that
/// expects one is refused and changes nothing.
#[tokio::test]
async fn a_write_that_expects_a_standing_the_database_cannot_confirm_is_refused() {
    use jarida_lib::domain::access::ports::dto::authenticated_account::PublisherStanding;
    use jarida_lib::domain::access::values::ReviewStatus;

    let db = spawn_db().await;
    let store = store(&db);
    let by = admin(&db, "ursula@example.com").await;
    let mut newsletter = draft(by, "Weekly Rust");
    assert_ok!(insert(&store, by, &newsletter).await);
    newsletter.publish(by, Utc::now().trunc_subsecs(6)).unwrap();
    let events_before = count(&db.pool(), "SELECT count(*) FROM audit_events").await;

    assert_matches!(
        store
            .update(
                &newsletter,
                NewsletterStatus::Draft,
                Some(&PublisherStanding {
                    review_status: ReviewStatus::Verified
                }),
                purgeable_before(),
                &event(by, AuditAction::NewsletterPublished, &newsletter)
            )
            .await,
        Err(UpdateNewsletterStoreError::StandingChanged)
    );

    assert_eq!(status_of(&db.pool(), &newsletter).await, "draft");
    assert_eq!(
        count(&db.pool(), "SELECT count(*) FROM audit_events").await,
        events_before
    );
    assert_no_unmatched_changes(&db.pool()).await;
}
