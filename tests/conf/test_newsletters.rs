//! Newsletters for tests that subscribe. They are stored through the newsletter datastore, each
//! write with its Audit Event, so they leave no unmatched Change Records behind.

use crate::conf::test_db::TestDb;
use chrono::{SubsecRound, TimeDelta, Utc};
use jarida_lib::domain::access::entities::account::Account;
use jarida_lib::domain::access::ports::access_datastore::AccessDatastorePort;
use jarida_lib::domain::access::values::PasswordHash;
use jarida_lib::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use jarida_lib::domain::newsletter::entities::newsletter::Newsletter;
use jarida_lib::domain::newsletter::entities::subscription::Subscription;
use jarida_lib::domain::newsletter::outbox::NewsletterOutbox;
use jarida_lib::domain::newsletter::ports::newsletter_datastore::NewsletterDatastorePort;
use jarida_lib::domain::newsletter::values::confirmation_token::ConfirmationToken;
use jarida_lib::domain::newsletter::values::description::Description;
use jarida_lib::domain::newsletter::values::newsletter_name::NewsletterName;
use jarida_lib::domain::newsletter::values::newsletter_status::NewsletterStatus;
use jarida_lib::domain::newsletter::values::slug::Slug;
use jarida_lib::domain::outbox::values::outbox_message::OutboxMessage;
use jarida_lib::domain::shared::ids::AccountId;
use jarida_lib::domain::shared::values::email::EmailAddress;
use jarida_lib::infra::database::postgres_client::PostgresClient;
use jarida_lib::outbound::datastore::access_datastore::AccessDatastore;
use jarida_lib::outbound::datastore::newsletter_datastore::NewsletterDatastore;
use uuid::Uuid;

/// The outbox message that owes `subscription`'s Confirmation Request, which carries `token`.
/// A test that writes a Subscription straight through the datastore passes it along.
pub fn confirmation_request(
    subscription: &Subscription,
    token: &ConfirmationToken,
) -> OutboxMessage<NewsletterOutbox> {
    OutboxMessage::new(NewsletterOutbox::ConfirmationRequest {
        subscription_id: *subscription.id(),
        token: token.clone(),
    })
}

/// Creates, publishes and deletes Newsletters in one test database, as an Owner of its own.
#[derive(Debug, Clone)]
pub struct TestNewsletters {
    store: NewsletterDatastore,
    owner: AccountId,
}

impl TestNewsletters {
    /// Inserts an Owner with an email address no test uses, who acts on every Newsletter.
    pub async fn new(db: &TestDb) -> Self {
        let client = || PostgresClient::new(&db.db_settings()).expect("Failed to build a client");
        let email = format!("newsletters-{}@example.com", Uuid::new_v4().simple());
        let owner = Account::owner(EmailAddress::new(&email).unwrap());
        AccessDatastore::new(client())
            .insert_owner(
                &owner,
                &PasswordHash::new("$argon2id$v=19$m=65536,t=3,p=4$c2FsdA$owner".to_string()),
                &AuditEvent::now(
                    Actor::Cli {
                        os_user: "tests".to_string(),
                    },
                    AuditAction::OwnerCreated,
                    Resource::account(&owner.id()),
                ),
            )
            .await
            .expect("Failed to insert the newsletters' owner");
        Self {
            store: NewsletterDatastore::new(client()),
            owner: owner.id(),
        }
    }

    fn event(&self, action: AuditAction, newsletter: &Newsletter) -> AuditEvent {
        AuditEvent::now(
            Actor::Account(self.owner),
            action,
            Resource::newsletter(newsletter.id()),
        )
    }

    /// Nothing these tests delete is ever purged.
    fn purgeable_before() -> chrono::DateTime<Utc> {
        Utc::now() - TimeDelta::days(30)
    }

    /// A stored Draft Newsletter called `name`.
    pub async fn draft(&self, name: &str) -> Newsletter {
        let name = NewsletterName::new(name).unwrap();
        let slug = Slug::from_name(&name);
        let newsletter = Newsletter::draft(
            name,
            slug,
            Description::new("About it").unwrap(),
            self.owner,
        );
        self.store
            .insert(
                &newsletter,
                Self::purgeable_before(),
                None,
                None,
                &self.event(AuditAction::NewsletterCreated, &newsletter),
            )
            .await
            .expect("Failed to insert a newsletter");
        newsletter
    }

    /// A stored Published Newsletter called `name`.
    pub async fn published(&self, name: &str) -> Newsletter {
        let mut newsletter = self.draft(name).await;
        newsletter
            .publish(self.owner, Utc::now().trunc_subsecs(6))
            .unwrap();
        self.save(
            &newsletter,
            NewsletterStatus::Draft,
            AuditAction::NewsletterPublished,
        )
        .await;
        newsletter
    }

    /// Unpublishes `newsletter`, stored Published, and commits.
    pub async fn unpublish(&self, newsletter: &mut Newsletter) {
        newsletter.unpublish().unwrap();
        self.save(
            newsletter,
            NewsletterStatus::Published,
            AuditAction::NewsletterUnpublished,
        )
        .await;
    }

    /// Deletes `newsletter`, stored with status `read_status`, and commits.
    pub async fn delete(&self, newsletter: &mut Newsletter) {
        let read_status = newsletter.status();
        newsletter
            .delete(self.owner, Utc::now().trunc_subsecs(6))
            .unwrap();
        self.save(newsletter, read_status, AuditAction::NewsletterDeleted)
            .await;
    }

    async fn save(
        &self,
        newsletter: &Newsletter,
        read_status: NewsletterStatus,
        action: AuditAction,
    ) {
        self.store
            .update(
                newsletter,
                read_status,
                None,
                Self::purgeable_before(),
                &self.event(action, newsletter),
            )
            .await
            .expect("Failed to update a newsletter");
    }
}

/// A Published Newsletter called `name`, for a test that only needs something to subscribe to.
pub async fn published_newsletter(db: &TestDb, name: &str) -> Newsletter {
    TestNewsletters::new(db).await.published(name).await
}
