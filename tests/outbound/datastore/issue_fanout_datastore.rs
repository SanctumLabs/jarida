//! Issue fan-outs against real Postgres: the Audience, chunking, replays, competing workers and
//! Cancel.

use crate::conf::test_db::{TestDb, spawn_db};
use chrono::{DateTime, Duration as TimeDelta, SubsecRound, Utc};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::ports::access_datastore::AccessDatastorePort;
use jarida_lib::domain::access::values::{PasswordHash, PostalAddress};
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::id::{IssueId, NewsletterId};
use jarida_lib::domain::newsletter::entities::issue::Issue;
use jarida_lib::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
use jarida_lib::domain::newsletter::issue_fanout::IssueFanout;
use jarida_lib::domain::newsletter::outbox::NewsletterOutbox;
use jarida_lib::domain::newsletter::ports::dto::issue::DeliveryCounts;
use jarida_lib::domain::newsletter::ports::issue_datastore::IssueDatastorePort;
use jarida_lib::domain::newsletter::ports::issue_fanout::{
    ChunkOutcome, FanoutEvents, IssueFanoutPort,
};
use jarida_lib::domain::newsletter::ports::newsletter_datastore::NewsletterDatastorePort;
use jarida_lib::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::issue_body::IssueBody;
use jarida_lib::domain::newsletter::values::issue_status::IssueStatus;
use jarida_lib::domain::newsletter::values::issue_subject::IssueSubject;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::rendition::Rendition;
use jarida_lib::domain::newsletter::values::slug::Slug;
use jarida_lib::domain::outbox::values::encoded_payload::EncodedPayload;
use jarida_lib::domain::outbox::values::outbox_kind::OutboxKind;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::access_datastore::AccessDatastore;
use jarida_lib::outbound::datastore::issue_datastore::IssueDatastore;
use jarida_lib::outbound::datastore::issue_fanout_datastore::IssueFanoutDatastore;
use jarida_lib::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use jarida_lib::outbound::datastore::outbox_datastore::OutboxDatastore;
use jarida_lib::outbound::outbox::newsletter_codec::JsonNewsletterCodec;
use std::time::Duration;
use uuid::Uuid;

const LEASE: Duration = Duration::from_secs(60);

struct Fixture {
    db: TestDb,
    issues: IssueDatastore,
    fanouts: IssueFanoutDatastore<JsonNewsletterCodec>,
    owner: AccountId,
    newsletter: NewsletterId,
}

fn client(db: &TestDb) -> PostgresClient {
    PostgresClient::new(&db.db_settings()).expect("Failed to build a client")
}

/// A database with an Owner and one Published Newsletter of theirs.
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
    let newsletter = published(&db, owner.id(), "Weekly Rust").await;
    Fixture {
        issues: IssueDatastore::new(client(&db)),
        fanouts: IssueFanoutDatastore::new(client(&db), JsonNewsletterCodec),
        db,
        owner: owner.id(),
        newsletter,
    }
}

async fn published(db: &TestDb, owner: AccountId, raw_name: &str) -> NewsletterId {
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
    sqlx::query(
        "UPDATE newsletters SET status = 'published', published_at = now(), published_by = $2 \
         WHERE id = $1",
    )
    .bind(newsletter.id().as_uuid())
    .bind(owner.as_uuid())
    .execute(&db.pool())
    .await
    .unwrap();
    *newsletter.id()
}

/// Stores a Subscription to `newsletter` in `status`, Confirmed at `confirmed_at` where the
/// status needs it. Returns its id.
async fn subscription(
    f: &Fixture,
    newsletter: NewsletterId,
    status: &str,
    confirmed_at: Option<DateTime<Utc>>,
) -> Uuid {
    let subscriber = Uuid::new_v4();
    sqlx::query("INSERT INTO subscribers (id, name, email) VALUES ($1, 'Reader', $2)")
        .bind(subscriber)
        .bind(format!("{subscriber}@example.com"))
        .execute(&f.db.pool())
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let ended = matches!(status, "unsubscribed" | "removed").then(Utc::now);
    sqlx::query(
        "INSERT INTO subscriptions \
            (id, subscriber_id, newsletter_id, status, subscribed_at, confirmed_at, ended_at) \
         VALUES ($1, $2, $3, $4, now() - interval '1 day', $5, $6)",
    )
    .bind(id)
    .bind(subscriber)
    .bind(newsletter.as_uuid())
    .bind(status)
    .bind(confirmed_at)
    .bind(ended)
    .execute(&f.db.pool())
    .await
    .unwrap();
    id
}

fn stamp(by: AccountId) -> Stamp {
    Stamp {
        at: Utc::now().trunc_subsecs(6),
        by,
    }
}

/// A Draft, stored and then Sent, as the Issue service would.
async fn sent_issue(f: &Fixture) -> Issue {
    let mut issue = Issue::draft(
        f.newsletter,
        IssueSubject::new("This week").unwrap(),
        IssueBody::new("Hello").unwrap(),
        stamp(f.owner),
    );
    let id = *issue.id();
    let event = |action| AuditEvent::now(Actor::Account(f.owner), action, Resource::issue(&id));
    f.issues
        .insert(&issue, &f.owner, None, &event(AuditAction::IssueCreated))
        .await
        .unwrap();
    let read = issue.clone();
    issue
        .begin_sending(
            Rendition::new("<p>Hello</p>".into(), "Hello".into()).unwrap(),
            PostalAddress::new("1 Main Street, Nairobi").unwrap(),
            stamp(f.owner),
        )
        .unwrap();
    f.issues
        .send(
            &issue,
            &read,
            &f.owner,
            None,
            &event(AuditAction::IssueSent),
        )
        .await
        .unwrap();
    issue
}

/// The Subscriptions the Issue Emails of `issue` are to, sorted, after checking every row is a
/// well-formed bulk Issue Email of `issue`.
async fn recorded(f: &Fixture, issue: &IssueId) -> Vec<Uuid> {
    let rows: Vec<(String, String, i16, Uuid, i16, Option<String>)> = sqlx::query_as(
        "SELECT kind, payload::text, payload_version, subject_id, priority, dedupe_key \
         FROM outbox_messages ORDER BY subject_id",
    )
    .fetch_all(&f.db.pool())
    .await
    .unwrap();
    rows.into_iter()
        .map(|(kind, json, version, subject_id, priority, dedupe_key)| {
            assert_eq!(kind, "newsletter_issue");
            assert_eq!(priority, 10);
            let decoded = JsonNewsletterCodec
                .decode(
                    OutboxKind::NewsletterIssue,
                    &EncodedPayload { version, json },
                )
                .unwrap();
            let NewsletterOutbox::IssueEmail {
                issue_id,
                subscription_id,
            } = decoded
            else {
                panic!("not an issue email");
            };
            assert_eq!(&issue_id, issue);
            assert_eq!(subscription_id.as_uuid(), subject_id);
            assert_eq!(
                dedupe_key,
                Some(format!("issue:{}:{subject_id}", issue.as_uuid()))
            );
            subject_id
        })
        .collect()
}

/// The events a fan-out chunk of `issue` may store.
fn events(issue: &Issue) -> FanoutEvents {
    let event = |action| {
        AuditEvent::now(
            Actor::System {
                process: "issue_fanout",
            },
            action,
            Resource::issue(issue.id()),
        )
    };
    FanoutEvents {
        finished: event(AuditAction::IssueFinishedSending),
        withdrawn: event(AuditAction::IssueCancelled),
    }
}

async fn stored(f: &Fixture, issue: &Issue) -> Issue {
    f.issues.find_by_id(issue.id()).await.unwrap().unwrap()
}

#[tokio::test]
async fn the_audience_is_the_subscriptions_confirmed_at_send_and_still_confirmed() {
    let f = fixture().await;
    let before = Utc::now() - TimeDelta::hours(1);
    let mut audience = Vec::new();
    for _ in 0..5 {
        audience.push(subscription(&f, f.newsletter, "confirmed", Some(before)).await);
    }
    subscription(&f, f.newsletter, "pending", None).await;
    subscription(&f, f.newsletter, "unsubscribed", Some(before)).await;
    let other = published(&f.db, f.owner, "Other News").await;
    subscription(&f, other, "confirmed", Some(before)).await;
    let issue = sent_issue(&f).await;
    // Confirmed after the Send: not in the Audience.
    subscription(
        &f,
        f.newsletter,
        "confirmed",
        Some(Utc::now() + TimeDelta::seconds(1)),
    )
    .await;

    let outcome = IssueFanout::new(f.fanouts.clone(), 2, LEASE)
        .fan_out_next()
        .await
        .unwrap();

    assert_eq!(outcome, Some(ChunkOutcome::Finished));
    audience.sort();
    assert_eq!(recorded(&f, issue.id()).await, audience);
    let after = stored(&f, &issue).await;
    assert_eq!(after.status(), IssueStatus::Sent);
    assert_eq!(after.version(), issue.version().next());
    assert_eq!(after.audience_count(), 5);
    // The fan-out is finished: nothing is left to claim.
    assert_eq!(f.fanouts.claim(LEASE).await.unwrap(), None);
    let (actor_kind, actor_detail): (String, Option<String>) = sqlx::query_as(
        "SELECT actor_kind, actor_detail FROM audit_events \
         WHERE action = 'issue.finished_sending' AND resource_id = $1",
    )
    .bind(issue.id().as_uuid().to_string())
    .fetch_one(&f.db.pool())
    .await
    .unwrap();
    assert_eq!(
        (actor_kind.as_str(), actor_detail.as_deref()),
        ("system", Some("issue_fanout"))
    );
}

#[tokio::test]
async fn an_issue_with_no_audience_is_sent_at_once() {
    let f = fixture().await;
    let issue = sent_issue(&f).await;

    let outcome = IssueFanout::new(f.fanouts.clone(), 100, LEASE)
        .fan_out_next()
        .await
        .unwrap();

    assert_eq!(outcome, Some(ChunkOutcome::Finished));
    assert!(recorded(&f, issue.id()).await.is_empty());
    let after = stored(&f, &issue).await;
    assert_eq!(after.status(), IssueStatus::Sent);
    assert_eq!(after.audience_count(), 0);
}

#[tokio::test]
async fn a_replayed_chunk_records_and_counts_nothing_twice() {
    let f = fixture().await;
    let before = Utc::now() - TimeDelta::hours(1);
    for _ in 0..3 {
        subscription(&f, f.newsletter, "confirmed", Some(before)).await;
    }
    let issue = sent_issue(&f).await;
    let claim = f.fanouts.claim(LEASE).await.unwrap().unwrap();
    let finished = events(&issue);
    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 2, LEASE, &finished)
            .await
            .unwrap(),
        ChunkOutcome::More
    );
    // As if the cursor had never moved: the same chunk comes round again.
    sqlx::query("UPDATE issue_fanouts SET cursor_id = NULL WHERE issue_id = $1")
        .bind(issue.id().as_uuid())
        .execute(&f.db.pool())
        .await
        .unwrap();

    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 2, LEASE, &finished)
            .await
            .unwrap(),
        ChunkOutcome::More
    );
    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 2, LEASE, &finished)
            .await
            .unwrap(),
        ChunkOutcome::Finished
    );

    assert_eq!(recorded(&f, issue.id()).await.len(), 3);
    assert_eq!(stored(&f, &issue).await.audience_count(), 3);
}

#[tokio::test]
async fn a_live_claim_keeps_other_workers_out_and_a_lapsed_one_is_fenced_off() {
    let f = fixture().await;
    subscription(
        &f,
        f.newsletter,
        "confirmed",
        Some(Utc::now() - TimeDelta::hours(1)),
    )
    .await;
    let issue = sent_issue(&f).await;
    let first = f.fanouts.claim(LEASE).await.unwrap().unwrap();
    assert_eq!(&first.issue_id, issue.id());
    assert_eq!(f.fanouts.claim(LEASE).await.unwrap(), None);

    // The first worker stalls past its lease, and a second takes over.
    sqlx::query("UPDATE issue_fanouts SET locked_until = now() - interval '1 second'")
        .execute(&f.db.pool())
        .await
        .unwrap();
    let second = f.fanouts.claim(LEASE).await.unwrap().unwrap();
    let finished = events(&issue);

    assert_eq!(
        f.fanouts
            .record_chunk(&first, 10, LEASE, &finished)
            .await
            .unwrap(),
        ChunkOutcome::Lost
    );
    assert!(recorded(&f, issue.id()).await.is_empty());
    assert_eq!(
        f.fanouts
            .record_chunk(&second, 10, LEASE, &finished)
            .await
            .unwrap(),
        ChunkOutcome::Finished
    );
    assert_eq!(recorded(&f, issue.id()).await.len(), 1);
}

#[tokio::test]
async fn a_cancelled_issue_stops_its_fan_out() {
    let f = fixture().await;
    subscription(
        &f,
        f.newsletter,
        "confirmed",
        Some(Utc::now() - TimeDelta::hours(1)),
    )
    .await;
    let mut issue = sent_issue(&f).await;
    let read = issue.clone();
    issue.cancel(stamp(f.owner)).unwrap();
    f.issues
        .update(
            &issue,
            &read,
            &f.owner,
            None,
            &AuditEvent::now(
                Actor::Account(f.owner),
                AuditAction::IssueCancelled,
                Resource::issue(issue.id()),
            ),
        )
        .await
        .unwrap();

    let outcome = IssueFanout::new(f.fanouts.clone(), 10, LEASE)
        .fan_out_next()
        .await
        .unwrap();

    assert_eq!(outcome, Some(ChunkOutcome::Stopped));
    assert!(recorded(&f, issue.id()).await.is_empty());
    assert_eq!(stored(&f, &issue).await.status(), IssueStatus::Cancelled);
    assert_eq!(f.fanouts.claim(LEASE).await.unwrap(), None);
}

#[tokio::test]
async fn an_issue_whose_newsletter_is_unpublished_mid_send_is_cancelled_by_the_fan_out() {
    let f = fixture().await;
    let before = Utc::now() - TimeDelta::hours(1);
    for _ in 0..3 {
        subscription(&f, f.newsletter, "confirmed", Some(before)).await;
    }
    let issue = sent_issue(&f).await;
    let claim = f.fanouts.claim(LEASE).await.unwrap().unwrap();
    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 2, LEASE, &events(&issue))
            .await
            .unwrap(),
        ChunkOutcome::More
    );
    sqlx::query("UPDATE newsletters SET status = 'unpublished' WHERE id = $1")
        .bind(f.newsletter.as_uuid())
        .execute(&f.db.pool())
        .await
        .unwrap();

    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 2, LEASE, &events(&issue))
            .await
            .unwrap(),
        ChunkOutcome::Withdrawn
    );

    // The first chunk stays recorded (delivery Discards it); nothing more is.
    assert_eq!(recorded(&f, issue.id()).await.len(), 2);
    let after = stored(&f, &issue).await;
    assert_eq!(after.status(), IssueStatus::Cancelled);
    assert_eq!(after.cancelled().unwrap().by, None);
    assert_eq!(after.version(), issue.version().next());
    assert_eq!(f.fanouts.claim(LEASE).await.unwrap(), None);
    let actor_kind: String = sqlx::query_scalar(
        "SELECT actor_kind FROM audit_events \
         WHERE action = 'issue.cancelled' AND resource_id = $1",
    )
    .bind(issue.id().as_uuid().to_string())
    .fetch_one(&f.db.pool())
    .await
    .unwrap();
    assert_eq!(actor_kind, "system");
}

/// Fans `issue` out in one chunk.
async fn fan_out(f: &Fixture, issue: &Issue) {
    let claim = f.fanouts.claim(LEASE).await.unwrap().unwrap();
    assert_eq!(
        f.fanouts
            .record_chunk(&claim, 100, LEASE, &events(issue))
            .await
            .unwrap(),
        ChunkOutcome::Finished
    );
}

/// Ends `count` of the pending Issue Emails of `issue` as `status`, `days` ago.
async fn end(f: &Fixture, issue: &Issue, status: &str, count: i64, days: i32) {
    let ended = sqlx::query(
        "UPDATE outbox_messages SET status = $2, completed_at = now() - make_interval(days => $4) \
         WHERE id IN (SELECT id FROM outbox_messages \
                      WHERE issue_id = $1 AND status = 'pending' LIMIT $3)",
    )
    .bind(issue.id().as_uuid())
    .bind(status)
    .bind(count)
    .bind(days)
    .execute(&f.db.pool())
    .await
    .unwrap();
    assert_eq!(ended.rows_affected(), count as u64);
}

#[tokio::test]
async fn an_issues_delivery_counts_outlive_its_issue_emails() {
    let f = fixture().await;
    for _ in 0..10 {
        subscription(&f, f.newsletter, "confirmed", Some(Utc::now())).await;
    }
    let issue = sent_issue(&f).await;
    fan_out(&f, &issue).await;
    // Another Issue's emails must not be counted as this one's.
    let other = sent_issue(&f).await;
    fan_out(&f, &other).await;
    end(&f, &other, "delivered", 10, 3).await;

    // Past their retention: 4 Delivered, 1 Discarded, 1 Dead. Still kept: 1 Delivered, 1 Dead.
    end(&f, &issue, "delivered", 4, 3).await;
    end(&f, &issue, "discarded", 1, 3).await;
    end(&f, &issue, "dead", 1, 31).await;
    end(&f, &issue, "delivered", 1, 1).await;
    end(&f, &issue, "dead", 1, 3).await;
    let expected = DeliveryCounts {
        audience: 10,
        pending: 2,
        delivered: 5,
        discarded: 1,
        dead: 2,
    };
    let counts = || async {
        f.issues
            .delivery(&f.newsletter, issue.id())
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(counts().await, expected);

    // Two instances forget at once, and then again: each row is counted once.
    let store = OutboxDatastore::new(client(&f.db));
    let forget = || {
        store.forget_finished(
            chrono::TimeDelta::days(7),
            chrono::TimeDelta::hours(48),
            chrono::TimeDelta::days(30),
        )
    };
    let (one, two) = tokio::join!(forget(), forget());
    assert_eq!(one.unwrap() + two.unwrap(), 16);
    assert_eq!(forget().await.unwrap(), 0);

    assert_eq!(counts().await, expected);
    let of_other = f
        .issues
        .delivery(&f.newsletter, other.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((of_other.audience, of_other.delivered), (10, 10));
}

#[tokio::test]
async fn an_issue_in_another_newsletter_has_no_delivery_counts() {
    let f = fixture().await;
    let elsewhere = published(&f.db, f.owner, "Elsewhere").await;
    let issue = sent_issue(&f).await;

    let counts = |newsletter| {
        let issues = f.issues.clone();
        let id = *issue.id();
        async move { issues.delivery(&newsletter, &id).await.unwrap() }
    };

    assert_eq!(counts(elsewhere).await, None);
    assert_eq!(counts(f.newsletter).await, Some(DeliveryCounts::default()));
}
