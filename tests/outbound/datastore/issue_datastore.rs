//! The Issue datastore against real Postgres.

use crate::conf::test_db::{TestDb, spawn_db};
use chrono::{DateTime, SubsecRound, Utc};
use claims::{assert_matches, assert_none};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::ports::access_datastore::AccessDatastorePort;
use jarida_lib::domain::access::values::{PasswordHash, PostalAddress};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::issue::{Issue, IssueChanges};
use jarida_lib::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
use jarida_lib::domain::newsletter::ports::dto::newsletter::Page;
use jarida_lib::domain::newsletter::ports::issue_datastore::{IssueDatastorePort, SaveIssueError};
use jarida_lib::domain::newsletter::ports::newsletter_datastore::NewsletterDatastorePort;
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::issue_body::IssueBody;
use jarida_lib::domain::newsletter::values::issue_subject::IssueSubject;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::rendition::Rendition;
use jarida_lib::domain::newsletter::values::slug::Slug;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::access_datastore::AccessDatastore;
use jarida_lib::outbound::datastore::issue_datastore::IssueDatastore;
use jarida_lib::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use sqlx::PgPool;

const UNMATCHED_CHANGES: &str =
    include_str!("../../../scripts/database/audit/unmatched_changes.sql");

struct Fixture {
    db: TestDb,
    store: IssueDatastore,
    owner: AccountId,
    newsletter: Newsletter,
}

fn client(db: &TestDb) -> PostgresClient {
    PostgresClient::new(&db.db_settings()).expect("Failed to build a client")
}

/// A database with an Owner and one Draft Newsletter of theirs.
async fn fixture() -> Fixture {
    let db = spawn_db().await;
    let owner = Account::owner(EmailAddress::new("owner@example.com").unwrap());
    AccessDatastore::new(client(&db))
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
        .unwrap();
    let newsletter = newsletter(&db, owner.id(), "Weekly Rust").await;
    Fixture {
        store: IssueDatastore::new(client(&db)),
        db,
        owner: owner.id(),
        newsletter,
    }
}

async fn newsletter(db: &TestDb, owner: AccountId, raw_name: &str) -> Newsletter {
    let name = NewsletterName::new(raw_name).unwrap();
    let slug = Slug::from_name(&name);
    let newsletter = Newsletter::draft(name, slug, Description::new("About it").unwrap(), owner);
    NewsletterDatastore::new(client(db))
        .insert(
            &newsletter,
            Utc::now(),
            None,
            None,
            &AuditEvent::now(
                Actor::Account(owner),
                AuditAction::NewsletterCreated,
                Resource::newsletter(newsletter.id()),
            ),
        )
        .await
        .unwrap();
    newsletter
}

fn address() -> PostalAddress {
    PostalAddress::new("1 Main Street\nNairobi").unwrap()
}

fn stamp(by: AccountId, at: DateTime<Utc>) -> Stamp {
    Stamp {
        at: at.trunc_subsecs(6),
        by,
    }
}

fn draft(f: &Fixture, subject: &str, at: DateTime<Utc>) -> Issue {
    Issue::draft(
        *f.newsletter.id(),
        IssueSubject::new(subject).unwrap(),
        IssueBody::new("# Hello\n\nIt is *Friday*.").unwrap(),
        stamp(f.owner, at),
    )
}

fn event(f: &Fixture, action: AuditAction, issue: &Issue) -> AuditEvent {
    AuditEvent::now(Actor::Account(f.owner), action, Resource::issue(issue.id()))
}

async fn insert(f: &Fixture, issue: &Issue) {
    f.store
        .insert(
            issue,
            &f.owner,
            None,
            &event(f, AuditAction::IssueCreated, issue),
        )
        .await
        .unwrap();
}

async fn update(f: &Fixture, issue: &Issue, read: &Issue) -> Result<(), SaveIssueError> {
    f.store
        .update(
            issue,
            read,
            &f.owner,
            None,
            &event(f, AuditAction::IssueUpdated, issue),
        )
        .await
}

async fn delete(f: &Fixture, issue: &Issue) -> Result<(), SaveIssueError> {
    f.store
        .delete(
            issue,
            &f.owner,
            None,
            &event(f, AuditAction::IssueDeleted, issue),
        )
        .await
}

async fn subjects(f: &Fixture, page: u32) -> Vec<String> {
    f.store
        .list(f.newsletter.id(), Page::new(page, 2).unwrap())
        .await
        .unwrap()
        .iter()
        .map(|i| i.subject().as_ref().to_string())
        .collect()
}

async fn assert_no_unmatched_changes(pool: &PgPool) {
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

#[tokio::test]
async fn an_issue_reads_back_whole_in_every_status() {
    let f = fixture().await;
    let mut issue = draft(&f, "First", Utc::now());
    insert(&f, &issue).await;
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(issue.clone())
    );

    let read = issue.clone();
    issue
        .edit(IssueChanges {
            subject: Some(IssueSubject::new("First, edited").unwrap()),
            body: None,
        })
        .unwrap();
    update(&f, &issue, &read).await.unwrap();

    let read = issue.clone();
    let rendition = Rendition::new("<h1>Hello</h1>".into(), "Hello".into()).unwrap();
    issue
        .begin_sending(rendition, address(), stamp(f.owner, Utc::now()))
        .unwrap();
    update(&f, &issue, &read).await.unwrap();
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(issue.clone())
    );

    let read = issue.clone();
    issue.cancel(stamp(f.owner, Utc::now())).unwrap();
    update(&f, &issue, &read).await.unwrap();
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(issue)
    );
    assert_no_unmatched_changes(&f.db.pool()).await;
}

#[tokio::test]
async fn an_update_from_a_stale_version_is_refused_and_stores_nothing() {
    let f = fixture().await;
    let mut issue = draft(&f, "First", Utc::now());
    insert(&f, &issue).await;
    let stored = issue.clone();
    issue
        .edit(IssueChanges {
            subject: Some(IssueSubject::new("Changed").unwrap()),
            body: None,
        })
        .unwrap();

    let mut stale = stored.clone();
    stale
        .begin_sending(
            Rendition::new("<p>x</p>".into(), "x".into()).unwrap(),
            address(),
            stamp(f.owner, Utc::now()),
        )
        .unwrap();
    let result = update(&f, &issue, &stale).await;

    assert_matches!(result, Err(SaveIssueError::Changed));
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(stored)
    );
    assert_no_unmatched_changes(&f.db.pool()).await;
}

/// Two editors read the same Draft and change different fields. The second write is refused,
/// so it cannot store its stale copy of the first editor's field.
#[tokio::test]
async fn two_updates_from_the_same_read_cannot_both_land() {
    let f = fixture().await;
    let read = draft(&f, "First", Utc::now());
    insert(&f, &read).await;
    let mut theirs = read.clone();
    theirs
        .edit(IssueChanges {
            subject: None,
            body: Some(IssueBody::new("Their body").unwrap()),
        })
        .unwrap();
    let mut mine = read.clone();
    mine.edit(IssueChanges {
        subject: Some(IssueSubject::new("My subject").unwrap()),
        body: None,
    })
    .unwrap();

    update(&f, &theirs, &read).await.unwrap();
    let result = update(&f, &mine, &read).await;

    assert_matches!(result, Err(SaveIssueError::Changed));
    assert_eq!(
        f.store.find(f.newsletter.id(), read.id()).await.unwrap(),
        Some(theirs)
    );
    assert_no_unmatched_changes(&f.db.pool()).await;
}

/// A write checks the Newsletter under a lock a Delete waits for: once the Newsletter is
/// Deleted, no create, edit or delete of its Issues lands.
#[tokio::test]
async fn no_write_lands_after_the_newsletter_is_deleted() {
    let f = fixture().await;
    let issue = draft(&f, "First", Utc::now());
    insert(&f, &issue).await;
    let mut newsletter = f.newsletter.clone();
    let read_status = newsletter.status();
    newsletter
        .delete(f.owner, Utc::now().trunc_subsecs(6))
        .unwrap();
    NewsletterDatastore::new(client(&f.db))
        .update(
            &newsletter,
            read_status,
            None,
            Utc::now() - chrono::TimeDelta::days(30),
            &AuditEvent::now(
                Actor::Account(f.owner),
                AuditAction::NewsletterDeleted,
                Resource::newsletter(newsletter.id()),
            ),
        )
        .await
        .unwrap();
    let mut edited = issue.clone();
    edited
        .edit(IssueChanges {
            subject: Some(IssueSubject::new("Edited").unwrap()),
            body: None,
        })
        .unwrap();

    assert_matches!(
        f.store
            .insert(
                &draft(&f, "Second", Utc::now()),
                &f.owner,
                None,
                &event(&f, AuditAction::IssueCreated, &issue),
            )
            .await,
        Err(SaveIssueError::NewsletterDeleted)
    );
    assert_matches!(
        update(&f, &edited, &issue).await,
        Err(SaveIssueError::NewsletterDeleted)
    );
    assert_matches!(
        delete(&f, &issue).await,
        Err(SaveIssueError::NewsletterDeleted)
    );
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(issue)
    );
    assert_no_unmatched_changes(&f.db.pool()).await;
}

#[tokio::test]
async fn only_a_draft_is_deleted() {
    let f = fixture().await;
    let draft_issue = draft(&f, "Draft", Utc::now());
    let mut sending = draft(&f, "Sending", Utc::now());
    insert(&f, &draft_issue).await;
    insert(&f, &sending).await;
    let read = sending.clone();
    sending
        .begin_sending(
            Rendition::new("<p>x</p>".into(), "x".into()).unwrap(),
            address(),
            stamp(f.owner, Utc::now()),
        )
        .unwrap();
    update(&f, &sending, &read).await.unwrap();

    delete(&f, &draft_issue).await.unwrap();
    assert_matches!(delete(&f, &sending).await, Err(SaveIssueError::Changed));

    assert_none!(
        f.store
            .find(f.newsletter.id(), draft_issue.id())
            .await
            .unwrap()
    );
    assert!(
        f.store
            .find(f.newsletter.id(), sending.id())
            .await
            .unwrap()
            .is_some()
    );
    assert_no_unmatched_changes(&f.db.pool()).await;
}

#[tokio::test]
async fn an_issue_is_found_only_under_its_own_newsletter() {
    let f = fixture().await;
    let other = newsletter(&f.db, f.owner, "Monthly Go").await;
    let issue = draft(&f, "First", Utc::now());
    insert(&f, &issue).await;

    assert_none!(f.store.find(other.id(), issue.id()).await.unwrap());
}

#[tokio::test]
async fn issues_are_listed_newest_first_one_page_at_a_time() {
    let f = fixture().await;
    let base = Utc::now();
    for n in 0..5 {
        let subject = format!("Issue {n}");
        insert(
            &f,
            &draft(&f, &subject, base + chrono::TimeDelta::seconds(n)),
        )
        .await;
    }
    let other = newsletter(&f.db, f.owner, "Monthly Go").await;
    f.store
        .insert(
            &Issue::draft(
                *other.id(),
                IssueSubject::new("Elsewhere").unwrap(),
                IssueBody::new("x").unwrap(),
                stamp(f.owner, base),
            ),
            &f.owner,
            None,
            &AuditEvent::now(
                Actor::Account(f.owner),
                AuditAction::IssueCreated,
                Resource::newsletter(other.id()),
            ),
        )
        .await
        .unwrap();

    assert_eq!(subjects(&f, 1).await, ["Issue 4", "Issue 3"]);
    assert_eq!(subjects(&f, 2).await, ["Issue 2", "Issue 1"]);
    assert_eq!(subjects(&f, 3).await, ["Issue 0"]);
}

#[tokio::test]
async fn a_send_to_a_newsletter_that_is_not_published_stores_nothing() {
    let f = fixture().await;
    let mut issue = draft(&f, "First", Utc::now());
    insert(&f, &issue).await;
    let read = issue.clone();
    issue
        .begin_sending(
            Rendition::new("<p>Hi</p>".into(), "Hi".into()).unwrap(),
            address(),
            stamp(f.owner, Utc::now()),
        )
        .unwrap();

    let result = f
        .store
        .send(
            &issue,
            &read,
            &f.owner,
            None,
            &event(&f, AuditAction::IssueSent, &issue),
        )
        .await;

    assert_matches!(result, Err(SaveIssueError::NewsletterNotPublished));
    assert_eq!(
        f.store.find(f.newsletter.id(), issue.id()).await.unwrap(),
        Some(read)
    );
    let fanouts: i64 = sqlx::query_scalar("SELECT count(*) FROM issue_fanouts")
        .fetch_one(&f.db.pool())
        .await
        .unwrap();
    assert_eq!(fanouts, 0);
}
