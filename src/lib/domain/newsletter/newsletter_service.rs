/*!
Module `newsletter_service` provides the canonical implementation of the [NewsletterServicePort]
port. All newsletter-lifecycle logic is defined here.
*/

use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::audit::{AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::entities::newsletter::{Newsletter, Publication, RestoreRefused};
use crate::domain::newsletter::ports::dto::newsletter::{
    CreateNewsletter, CreateNewsletterError, DeleteNewsletterError, GetNewsletterError,
    ListNewslettersError, Page, PublishNewsletterError, RestoreNewsletterError, UpdateNewsletter,
    UpdateNewsletterError,
};
use crate::domain::newsletter::ports::newsletter_datastore::{
    NewsletterDatastorePort, SaveNewsletterError, UpdateNewsletterStoreError,
};
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use crate::domain::newsletter::values::restore_window::RestoreWindow;
use crate::domain::newsletter::values::slug::Slug;
use chrono::{DateTime, Utc};

/// How many times a change is attempted when a concurrent write changes the Newsletter between
/// reading it and storing the change.
const ATTEMPTS: usize = 2;

/// Canonical implementation of the [NewsletterServicePort] port, through which the Newsletter
/// lifecycle is consumed.
#[derive(Debug, Clone)]
pub struct NewsletterService<D>
where
    D: NewsletterDatastorePort,
{
    datastore: D,
    restore_window: RestoreWindow,
}

impl<D> NewsletterService<D>
where
    D: NewsletterDatastorePort,
{
    pub fn new(datastore: D, restore_window: RestoreWindow) -> Self {
        Self {
            datastore,
            restore_window,
        }
    }

    /// Deleted Newsletters deleted before this are Permanently Deleted at `now`.
    fn purgeable_before(&self, now: &DateTime<Utc>) -> DateTime<Utc> {
        self.restore_window.purgeable_before(now)
    }
}

fn may_manage_newsletters(caller: &AuthenticatedAccount) -> bool {
    caller.account.role().can_manage_newsletters()
}

fn event(
    caller: &AuthenticatedAccount,
    action: AuditAction,
    newsletter: &Newsletter,
) -> AuditEvent {
    AuditEvent::now(
        caller.actor(),
        action,
        Resource::newsletter(newsletter.id()),
    )
}

fn changed_concurrently() -> anyhow::Error {
    anyhow::anyhow!("the newsletter kept changing while it was being updated")
}

impl<D> NewsletterServicePort for NewsletterService<D>
where
    D: NewsletterDatastorePort,
{
    #[tracing::instrument(name = "Create newsletter", skip_all)]
    async fn create(
        &self,
        caller: &AuthenticatedAccount,
        req: CreateNewsletter,
    ) -> Result<Newsletter, CreateNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(CreateNewsletterError::Forbidden);
        }
        let slug = Slug::from_name(&req.name);
        let draft = Newsletter::draft(req.name, slug, req.description, caller.account.id());
        let audit = event(caller, AuditAction::NewsletterCreated, &draft);
        let purgeable_before = self.purgeable_before(&Utc::now());
        // The datastore picks the Slug, suffixing it when the plain one is taken.
        let slug = match self
            .datastore
            .insert(&draft, purgeable_before, &audit)
            .await
        {
            Ok(slug) => slug,
            Err(SaveNewsletterError::NameTaken) => return Err(CreateNewsletterError::NameTaken),
            Err(SaveNewsletterError::Unknown(e)) => return Err(e.into()),
        };
        Ok(Newsletter::restore_from_storage(
            *draft.id(),
            draft.name().clone(),
            slug,
            draft.description().clone(),
            *draft.created_by(),
            draft.status(),
            draft.published().copied(),
            draft.deleted().copied(),
            draft.icon().cloned(),
            draft.banner().cloned(),
        ))
    }

    #[tracing::instrument(name = "Update newsletter", skip_all)]
    async fn update(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
        req: UpdateNewsletter,
    ) -> Result<Newsletter, UpdateNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(UpdateNewsletterError::Forbidden);
        }
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .datastore
                .find(id)
                .await?
                .ok_or(UpdateNewsletterError::NotFound)?;
            let read_status = newsletter.status();
            if let Some(name) = req.name.clone() {
                newsletter
                    .rename(name)
                    .map_err(|_| UpdateNewsletterError::Deleted)?;
            }
            if let Some(description) = req.description.clone() {
                newsletter
                    .describe(description)
                    .map_err(|_| UpdateNewsletterError::Deleted)?;
            }
            let audit = event(caller, AuditAction::NewsletterUpdated, &newsletter);
            let purgeable_before = self.purgeable_before(&Utc::now());
            match self
                .datastore
                .update(&newsletter, read_status, purgeable_before, &audit)
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(UpdateNewsletterError::NameTaken);
                }
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    tracing::debug!("the newsletter changed while updating; looking again");
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Publish newsletter", skip_all)]
    async fn publish(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, PublishNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(PublishNewsletterError::Forbidden);
        }
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .datastore
                .find(id)
                .await?
                .ok_or(PublishNewsletterError::NotFound)?;
            let read_status = newsletter.status();
            let now = Utc::now();
            match newsletter
                .publish(caller.account.id(), now)
                .map_err(|_| PublishNewsletterError::Deleted)?
            {
                Publication::AlreadyPublished => return Ok(newsletter),
                Publication::Published => {}
            }
            let audit = event(caller, AuditAction::NewsletterPublished, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    tracing::debug!("the newsletter changed while publishing; looking again");
                }
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(anyhow::anyhow!("publishing a newsletter claimed its name").into());
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Delete newsletter", skip_all)]
    async fn delete(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, DeleteNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(DeleteNewsletterError::Forbidden);
        }
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .datastore
                .find(id)
                .await?
                .ok_or(DeleteNewsletterError::NotFound)?;
            let read_status = newsletter.status();
            let now = Utc::now();
            newsletter
                .delete(caller.account.id(), now)
                .map_err(|_| DeleteNewsletterError::AlreadyDeleted)?;
            let audit = event(caller, AuditAction::NewsletterDeleted, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    tracing::debug!("the newsletter changed while deleting; looking again");
                }
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(anyhow::anyhow!("deleting a newsletter claimed its name").into());
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "Restore newsletter", skip_all)]
    async fn restore(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, RestoreNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(RestoreNewsletterError::Forbidden);
        }
        for _ in 0..ATTEMPTS {
            let mut newsletter = self
                .datastore
                .find(id)
                .await?
                .ok_or(RestoreNewsletterError::NotFound)?;
            let read_status = newsletter.status();
            let now = Utc::now();
            newsletter
                .restore(now, &self.restore_window)
                .map_err(|refused| match refused {
                    RestoreRefused::NotDeleted => RestoreNewsletterError::NotDeleted,
                    RestoreRefused::PermanentlyDeleted => {
                        RestoreNewsletterError::PermanentlyDeleted
                    }
                })?;
            let audit = event(caller, AuditAction::NewsletterRestored, &newsletter);
            match self
                .datastore
                .update(
                    &newsletter,
                    read_status,
                    self.purgeable_before(&now),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(newsletter),
                Err(UpdateNewsletterStoreError::StatusChanged) => {
                    tracing::debug!("the newsletter changed while restoring; looking again");
                }
                // Its name is held by its own Deleted self until the window closes, so no other
                // Newsletter can have taken it.
                Err(UpdateNewsletterStoreError::NameTaken) => {
                    return Err(
                        anyhow::anyhow!("restoring a newsletter found its name taken").into(),
                    );
                }
                Err(UpdateNewsletterStoreError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    #[tracing::instrument(name = "List newsletters for admins", skip_all)]
    async fn list_for_admins(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<Vec<Newsletter>, ListNewslettersError> {
        if !may_manage_newsletters(caller) {
            return Err(ListNewslettersError::Forbidden);
        }
        Ok(self.datastore.list_for_admins().await?)
    }

    #[tracing::instrument(name = "Get newsletter for admins", skip_all)]
    async fn get_for_admins(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Newsletter, GetNewsletterError> {
        if !may_manage_newsletters(caller) {
            return Err(GetNewsletterError::Forbidden);
        }
        self.datastore
            .find(id)
            .await?
            .ok_or(GetNewsletterError::NotFound)
    }

    #[tracing::instrument(name = "List published newsletters", skip_all)]
    async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
        self.datastore.list_published(page).await
    }

    #[tracing::instrument(name = "Get published newsletter", skip_all)]
    async fn get_published(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
        Ok(self
            .datastore
            .find(id)
            .await?
            .filter(|n| n.status() == NewsletterStatus::Published))
    }

    fn restore_window(&self) -> &RestoreWindow {
        &self.restore_window
    }
}

#[cfg(test)]
mod tests {
    use super::NewsletterService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::SessionId;
    use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
    use crate::domain::access::values::{AccountStatus, Role};
    use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
    use crate::domain::newsletter::ports::dto::newsletter::{
        CreateNewsletter, CreateNewsletterError, DeleteNewsletterError, GetNewsletterError, Page,
        PublishNewsletterError, RestoreNewsletterError, UpdateNewsletter, UpdateNewsletterError,
    };
    use crate::domain::newsletter::ports::newsletter_datastore::{
        NewsletterDatastorePort, SaveNewsletterError, UpdateNewsletterStoreError,
    };
    use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::restore_window::RestoreWindow;
    use crate::domain::newsletter::values::slug::Slug;
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_matches, assert_none};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct Stored {
        newsletter: Newsletter,
        purged: bool,
    }

    #[derive(Debug, Default)]
    struct State {
        newsletters: Vec<Stored>,
        audit: Vec<AuditEvent>,
        /// A competing write that lands just before the next `update` checks the stored status.
        before_next_update: Option<Newsletter>,
    }

    /// In-memory adapter for [NewsletterDatastorePort]: everything behind one lock, so each
    /// method is atomic, as a transaction is.
    #[derive(Debug, Clone, Default)]
    struct InMemoryNewsletterDatastore {
        state: Arc<Mutex<State>>,
    }

    impl InMemoryNewsletterDatastore {
        fn with_newsletter(&self, newsletter: Newsletter) {
            self.state.lock().unwrap().newsletters.push(Stored {
                newsletter,
                purged: false,
            });
        }

        /// Commit `newsletter` as a competing write just before the next `update`.
        fn before_next_update(&self, newsletter: Newsletter) {
            self.state.lock().unwrap().before_next_update = Some(newsletter);
        }

        fn audit(&self) -> Vec<AuditEvent> {
            self.state.lock().unwrap().audit.clone()
        }

        fn audit_actions(&self) -> Vec<AuditAction> {
            self.audit().iter().map(AuditEvent::action).collect()
        }

        fn is_purged(&self, id: &NewsletterId) -> bool {
            let state = self.state.lock().unwrap();
            state
                .newsletters
                .iter()
                .find(|s| s.newsletter.id() == id)
                .is_some_and(|s| s.purged)
        }
    }

    fn is_purgeable(newsletter: &Newsletter, purgeable_before: DateTime<Utc>) -> bool {
        newsletter
            .deleted()
            .is_some_and(|deleted| deleted.at < purgeable_before)
    }

    impl State {
        fn live(&self) -> impl Iterator<Item = &Newsletter> {
            self.newsletters
                .iter()
                .filter(|s| !s.purged)
                .map(|s| &s.newsletter)
        }

        /// Whether a Newsletter other than `id` that would survive purging holds the name.
        fn name_taken(
            &self,
            id: &NewsletterId,
            name: &NewsletterName,
            purgeable_before: DateTime<Utc>,
        ) -> bool {
            self.live().any(|n| {
                n.id() != id && n.name().key() == name.key() && !is_purgeable(n, purgeable_before)
            })
        }

        fn purge_where(
            &mut self,
            actor: &Actor,
            purgeable_before: DateTime<Utc>,
            collides: impl Fn(&Newsletter) -> bool,
        ) {
            let mut audit = Vec::new();
            for stored in &mut self.newsletters {
                let n = &stored.newsletter;
                if !stored.purged && is_purgeable(n, purgeable_before) && collides(n) {
                    stored.purged = true;
                    audit.push(AuditEvent::now(
                        actor.clone(),
                        AuditAction::NewsletterPurged,
                        Resource::newsletter(n.id()),
                    ));
                }
            }
            self.audit.extend(audit);
        }
    }

    impl NewsletterDatastorePort for InMemoryNewsletterDatastore {
        async fn insert(
            &self,
            newsletter: &Newsletter,
            purgeable_before: DateTime<Utc>,
            event: &AuditEvent,
        ) -> Result<Slug, SaveNewsletterError> {
            let mut state = self.state.lock().unwrap();
            if state.name_taken(newsletter.id(), newsletter.name(), purgeable_before) {
                return Err(SaveNewsletterError::NameTaken);
            }
            let key = newsletter.name().key();
            state.purge_where(event.actor(), purgeable_before, |n| n.name().key() == key);

            let mut slug = newsletter.slug().clone();
            let mut n = 1;
            loop {
                let held = slug.clone();
                state.purge_where(event.actor(), purgeable_before, |other| {
                    other.slug() == &held
                });
                if !state.live().any(|other| other.slug() == &slug) {
                    break;
                }
                n += 1;
                slug = newsletter.slug().with_suffix(n);
            }

            let stored = Newsletter::restore_from_storage(
                *newsletter.id(),
                newsletter.name().clone(),
                slug.clone(),
                newsletter.description().clone(),
                *newsletter.created_by(),
                newsletter.status(),
                newsletter.published().copied(),
                newsletter.deleted().copied(),
                newsletter.icon().cloned(),
                newsletter.banner().cloned(),
            );
            state.newsletters.push(Stored {
                newsletter: stored,
                purged: false,
            });
            state.audit.push(event.clone());
            Ok(slug)
        }

        async fn update(
            &self,
            newsletter: &Newsletter,
            read_status: NewsletterStatus,
            purgeable_before: DateTime<Utc>,
            event: &AuditEvent,
        ) -> Result<(), UpdateNewsletterStoreError> {
            let mut state = self.state.lock().unwrap();
            if let Some(competing) = state.before_next_update.take() {
                let slot = state
                    .newsletters
                    .iter_mut()
                    .find(|s| s.newsletter.id() == competing.id())
                    .expect("the competing write is for a stored newsletter");
                slot.newsletter = competing;
            }
            let stored_status = state
                .live()
                .find(|n| n.id() == newsletter.id())
                .map(Newsletter::status);
            if stored_status != Some(read_status) {
                return Err(UpdateNewsletterStoreError::StatusChanged);
            }
            if state.name_taken(newsletter.id(), newsletter.name(), purgeable_before) {
                return Err(UpdateNewsletterStoreError::NameTaken);
            }
            let key = newsletter.name().key();
            state.purge_where(event.actor(), purgeable_before, |n| {
                n.id() != newsletter.id() && n.name().key() == key
            });
            let slot = state
                .newsletters
                .iter_mut()
                .find(|s| s.newsletter.id() == newsletter.id())
                .expect("checked above");
            slot.newsletter = newsletter.clone();
            state.audit.push(event.clone());
            Ok(())
        }

        async fn find(&self, id: &NewsletterId) -> Result<Option<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.live().find(|n| n.id() == id).cloned())
        }

        async fn list_published(&self, page: Page) -> Result<Vec<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let mut published: Vec<Newsletter> = state
                .live()
                .filter(|n| n.status() == NewsletterStatus::Published)
                .cloned()
                .collect();
            published.sort_by_key(|n| std::cmp::Reverse(n.published().map(|p| p.at)));
            Ok(published
                .into_iter()
                .skip(page.offset() as usize)
                .take(page.per_page() as usize)
                .collect())
        }

        async fn list_for_admins(&self) -> Result<Vec<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let mut all: Vec<Newsletter> = state.live().cloned().collect();
            all.reverse();
            Ok(all)
        }
    }

    struct Fixture {
        service: NewsletterService<InMemoryNewsletterDatastore>,
        datastore: InMemoryNewsletterDatastore,
        admin: AuthenticatedAccount,
    }

    fn fixture() -> Fixture {
        let datastore = InMemoryNewsletterDatastore::default();
        let window = RestoreWindow::from_days(30).unwrap();
        let account = Account::restore(
            AccountId::new(),
            EmailAddress::new("admin@example.com").unwrap(),
            Role::Admin,
            AccountStatus::Active,
        );
        Fixture {
            service: NewsletterService::new(datastore.clone(), window),
            datastore,
            admin: AuthenticatedAccount {
                account,
                session_id: SessionId::new(),
            },
        }
    }

    fn name(raw: &str) -> NewsletterName {
        NewsletterName::new(raw).unwrap()
    }

    fn create(raw_name: &str) -> CreateNewsletter {
        CreateNewsletter {
            name: name(raw_name),
            description: Description::new("Rust news").unwrap(),
        }
    }

    fn rename(raw_name: &str) -> UpdateNewsletter {
        UpdateNewsletter {
            name: Some(name(raw_name)),
            description: None,
        }
    }

    async fn created(f: &Fixture, raw_name: &str) -> Newsletter {
        f.service.create(&f.admin, create(raw_name)).await.unwrap()
    }

    /// A Newsletter stored as it would be after `deleted_at`, without going through the service.
    fn deleted_newsletter(raw_name: &str, deleted_at: DateTime<Utc>) -> Newsletter {
        let name = name(raw_name);
        let mut newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Gone").unwrap(),
            AccountId::new(),
        );
        newsletter.delete(AccountId::new(), deleted_at).unwrap();
        newsletter
    }

    fn published_newsletter(raw_name: &str, published_at: DateTime<Utc>) -> Newsletter {
        let name = name(raw_name);
        let mut newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Rust news").unwrap(),
            AccountId::new(),
        );
        newsletter.publish(AccountId::new(), published_at).unwrap();
        newsletter
    }

    #[tokio::test]
    async fn an_admin_creates_a_draft_with_an_audit_event() {
        let f = fixture();

        let newsletter = created(&f, "Weekly Rust").await;

        assert_eq!(newsletter.status(), NewsletterStatus::Draft);
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        assert_eq!(newsletter.created_by(), &f.admin.account.id());
        let stored = f.datastore.find(newsletter.id()).await.unwrap();
        assert_eq!(stored, Some(newsletter.clone()));
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::NewsletterCreated);
        assert_eq!(audit[0].actor(), &f.admin.actor());
        assert_eq!(audit[0].resource(), &Resource::newsletter(newsletter.id()));
    }

    #[tokio::test]
    async fn a_taken_name_is_name_taken_regardless_of_case() {
        let f = fixture();
        created(&f, "Weekly Rust").await;
        let other = created(&f, "Fortnightly Rust").await;
        let audit = f.datastore.audit().len();

        assert_matches!(
            f.service.create(&f.admin, create("WEEKLY rust")).await,
            Err(CreateNewsletterError::NameTaken)
        );
        assert_matches!(
            f.service
                .update(&f.admin, other.id(), rename("weekly RUST"))
                .await,
            Err(UpdateNewsletterError::NameTaken)
        );

        assert_eq!(f.datastore.audit().len(), audit);
    }

    #[tokio::test]
    async fn a_name_held_by_a_restorable_deleted_newsletter_is_taken() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f.service.create(&f.admin, create("Weekly Rust")).await;

        assert_matches!(result, Err(CreateNewsletterError::NameTaken));
        assert!(!f.datastore.is_purged(newsletter.id()));
    }

    #[tokio::test]
    async fn a_name_held_past_the_window_is_freed_and_the_old_newsletter_purged() {
        let f = fixture();
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());

        let newsletter = created(&f, "weekly rust").await;

        assert!(f.datastore.is_purged(old.id()));
        assert_eq!(f.datastore.find(old.id()).await.unwrap(), None);
        // The old Newsletter's Slug was freed with its name.
        assert_eq!(newsletter.slug().as_ref(), "weekly-rust");
        let audit = f.datastore.audit();
        let actions: Vec<_> = audit.iter().map(AuditEvent::action).collect();
        assert_eq!(
            actions,
            [
                AuditAction::NewsletterPurged,
                AuditAction::NewsletterCreated
            ]
        );
        assert_eq!(audit[0].actor(), &f.admin.actor());
        assert_eq!(audit[0].resource(), &Resource::newsletter(old.id()));
    }

    #[tokio::test]
    async fn slugs_collide_into_a_suffix() {
        let f = fixture();

        let first = created(&f, "Rust").await;
        let second = created(&f, "Rust!").await;
        let third = created(&f, "RUST?").await;

        assert_eq!(first.slug().as_ref(), "rust");
        assert_eq!(second.slug().as_ref(), "rust-2");
        assert_eq!(third.slug().as_ref(), "rust-3");
    }

    #[tokio::test]
    async fn publishing_makes_it_public_once() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        assert_none!(f.service.get_published(newsletter.id()).await.unwrap());

        let published = f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        let again = f.service.publish(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(published.status(), NewsletterStatus::Published);
        let stamp = published.published().unwrap();
        assert_eq!(stamp.by, f.admin.account.id());
        assert_eq!(again, published);
        assert_eq!(
            f.service.get_published(newsletter.id()).await.unwrap(),
            Some(published)
        );
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterPublished
            ]
        );
    }

    #[tokio::test]
    async fn publishing_a_deleted_newsletter_is_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f.service.publish(&f.admin, newsletter.id()).await;

        assert_matches!(result, Err(PublishNewsletterError::Deleted));
    }

    #[tokio::test]
    async fn renaming_keeps_the_slug() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;

        let renamed = f
            .service
            .update(&f.admin, newsletter.id(), rename("Fortnightly Rust"))
            .await
            .unwrap();

        assert_eq!(renamed.name().as_ref(), "Fortnightly Rust");
        assert_eq!(renamed.slug().as_ref(), "weekly-rust");
        assert_eq!(renamed.description(), newsletter.description());
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(renamed)
        );
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterUpdated
            ]
        );
    }

    #[tokio::test]
    async fn a_newsletter_can_be_renamed_in_letter_case_only() {
        let f = fixture();
        let newsletter = created(&f, "weekly rust").await;

        let renamed = f
            .service
            .update(&f.admin, newsletter.id(), rename("Weekly Rust"))
            .await
            .unwrap();

        assert_eq!(renamed.name().as_ref(), "Weekly Rust");
    }

    #[tokio::test]
    async fn editing_a_deleted_newsletter_is_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let result = f
            .service
            .update(&f.admin, newsletter.id(), rename("Other"))
            .await;

        assert_matches!(result, Err(UpdateNewsletterError::Deleted));
    }

    #[tokio::test]
    async fn deleting_records_who_and_when() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let before = Utc::now();

        let deleted = f.service.delete(&f.admin, newsletter.id()).await.unwrap();
        let again = f.service.delete(&f.admin, newsletter.id()).await;

        assert_eq!(deleted.status(), NewsletterStatus::Deleted);
        let Stamp { at, by } = *deleted.deleted().unwrap();
        assert_eq!(by, f.admin.account.id());
        assert!(before <= at && at <= Utc::now());
        assert_matches!(again, Err(DeleteNewsletterError::AlreadyDeleted));
        assert_eq!(
            f.datastore.audit_actions(),
            [
                AuditAction::NewsletterCreated,
                AuditAction::NewsletterDeleted
            ]
        );
    }

    #[tokio::test]
    async fn restoring_within_the_window_brings_it_back_published() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        f.service.publish(&f.admin, newsletter.id()).await.unwrap();
        f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        let restored = f.service.restore(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(restored.status(), NewsletterStatus::Published);
        assert_eq!(restored.deleted(), None);
        assert_eq!(
            f.datastore.find(newsletter.id()).await.unwrap(),
            Some(restored)
        );
        assert_eq!(
            f.datastore.audit_actions().last(),
            Some(&AuditAction::NewsletterRestored)
        );
        assert_matches!(
            f.service.restore(&f.admin, newsletter.id()).await,
            Err(RestoreNewsletterError::NotDeleted)
        );
    }

    #[tokio::test]
    async fn restoring_after_the_window_is_permanently_deleted() {
        let f = fixture();
        let old = deleted_newsletter("Weekly Rust", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(old.clone());

        let result = f.service.restore(&f.admin, old.id()).await;

        assert_matches!(result, Err(RestoreNewsletterError::PermanentlyDeleted));
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn a_publish_raced_by_a_delete_answers_deleted() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let mut deleted = newsletter.clone();
        deleted.delete(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(deleted);

        let result = f.service.publish(&f.admin, newsletter.id()).await;

        assert_matches!(result, Err(PublishNewsletterError::Deleted));
        assert_eq!(
            f.datastore.audit_actions(),
            [AuditAction::NewsletterCreated]
        );
    }

    #[tokio::test]
    async fn a_delete_raced_by_a_publish_deletes_the_published_newsletter() {
        let f = fixture();
        let newsletter = created(&f, "Weekly Rust").await;
        let mut published = newsletter.clone();
        published.publish(AccountId::new(), Utc::now()).unwrap();
        f.datastore.before_next_update(published);

        let deleted = f.service.delete(&f.admin, newsletter.id()).await.unwrap();

        assert_eq!(deleted.status(), NewsletterStatus::Deleted);
        assert!(deleted.published().is_some());
    }

    #[tokio::test]
    async fn only_published_newsletters_are_listed_publicly_newest_first() {
        let f = fixture();
        let now = Utc::now();
        let older = published_newsletter("Older", now - TimeDelta::days(2));
        let newer = published_newsletter("Newer", now - TimeDelta::days(1));
        let mut deleted = published_newsletter("Deleted", now - TimeDelta::hours(1));
        deleted.delete(AccountId::new(), now).unwrap();
        for newsletter in [older.clone(), newer.clone(), deleted] {
            f.datastore.with_newsletter(newsletter);
        }
        created(&f, "A Draft").await;

        let all = f
            .service
            .list_published(Page::new(1, 10).unwrap())
            .await
            .unwrap();
        let second = f
            .service
            .list_published(Page::new(2, 1).unwrap())
            .await
            .unwrap();

        assert_eq!(all, [newer, older.clone()]);
        assert_eq!(second, [older]);
    }

    #[tokio::test]
    async fn get_published_hides_drafts_and_deleted() {
        let f = fixture();
        let draft = created(&f, "A Draft").await;
        let gone = created(&f, "Gone").await;
        f.service.publish(&f.admin, gone.id()).await.unwrap();
        f.service.delete(&f.admin, gone.id()).await.unwrap();
        let live = created(&f, "Live").await;
        let live = f.service.publish(&f.admin, live.id()).await.unwrap();

        assert_none!(f.service.get_published(draft.id()).await.unwrap());
        assert_none!(f.service.get_published(gone.id()).await.unwrap());
        assert_none!(f.service.get_published(&NewsletterId::new()).await.unwrap());
        assert_eq!(
            f.service.get_published(live.id()).await.unwrap(),
            Some(live)
        );
    }

    #[tokio::test]
    async fn admins_see_every_newsletter_that_is_not_purged() {
        let f = fixture();
        let draft = created(&f, "A Draft").await;
        let gone = created(&f, "Gone").await;
        f.service.delete(&f.admin, gone.id()).await.unwrap();
        let purged = deleted_newsletter("Purged", Utc::now() - TimeDelta::days(31));
        f.datastore.with_newsletter(purged.clone());
        created(&f, "Purged").await;

        let listed = f.service.list_for_admins(&f.admin).await.unwrap();

        let names: Vec<&str> = listed.iter().map(|n| n.name().as_ref()).collect();
        assert_eq!(names, ["Purged", "Gone", "A Draft"]);
        assert_eq!(
            f.service
                .get_for_admins(&f.admin, gone.id())
                .await
                .unwrap()
                .status(),
            NewsletterStatus::Deleted
        );
        assert_eq!(
            f.service
                .get_for_admins(&f.admin, draft.id())
                .await
                .unwrap(),
            draft
        );
    }

    #[tokio::test]
    async fn unknown_newsletters_are_not_found() {
        let f = fixture();
        let id = NewsletterId::new();

        assert_matches!(
            f.service.update(&f.admin, &id, rename("Other")).await,
            Err(UpdateNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.publish(&f.admin, &id).await,
            Err(PublishNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.delete(&f.admin, &id).await,
            Err(DeleteNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.restore(&f.admin, &id).await,
            Err(RestoreNewsletterError::NotFound)
        );
        assert_matches!(
            f.service.get_for_admins(&f.admin, &id).await,
            Err(GetNewsletterError::NotFound)
        );
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn the_service_reports_its_restore_window() {
        let f = fixture();

        assert_eq!(
            f.service.restore_window(),
            &RestoreWindow::from_days(30).unwrap()
        );
        // Listing is not an audited action.
        assert!(
            f.service
                .list_for_admins(&f.admin)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(f.datastore.audit().is_empty());
    }
}
