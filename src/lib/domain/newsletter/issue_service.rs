/*!
The canonical implementation of [IssueServicePort]: writing a Newsletter's Issues.

Drafts are written, edited and deleted here; Send freezes one and starts its fan-out, which a
worker finishes (see `inbound/worker/issue_fanout.rs`); Cancel stops it, and the emails it recorded
that have not gone out.
*/

use crate::domain::access::ports::dto::authenticated_account::{
    AuthenticatedAccount, PublisherStanding,
};
use crate::domain::access::values::PostalAddress;
use crate::domain::audit::{AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
use crate::domain::newsletter::permission::{may_manage, may_publish, may_write};
use crate::domain::newsletter::ports::dto::issue::{
    CancelIssueError, CreateIssue, CreateIssueError, DeliveryCounts, EditIssueError, GetIssueError,
    SendIssueError,
};
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::newsletter::ports::issue_datastore::{IssueDatastorePort, SaveIssueError};
use crate::domain::newsletter::ports::issue_renderer::IssueRendererPort;
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::values::issue_status::IssueStatus;
use crate::domain::newsletter::values::issue_version::IssueVersion;
use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
use anyhow::anyhow;
use chrono::Utc;

/// How many times a change is attempted when a concurrent write changes the Issue between
/// reading it and storing the change.
const ATTEMPTS: usize = 2;

#[derive(Debug, Clone)]
pub struct IssueService<D: IssueDatastorePort, R: IssueRendererPort> {
    datastore: D,
    renderer: R,
    /// Printed in the footer of a staff-owned Newsletter's Issue Emails, which have no
    /// Publisher Profile to take one from. `None` refuses those Sends.
    platform_postal_address: Option<PostalAddress>,
}

impl<D: IssueDatastorePort, R: IssueRendererPort> IssueService<D, R> {
    pub fn new(datastore: D, renderer: R, platform_postal_address: Option<PostalAddress>) -> Self {
        Self {
            datastore,
            renderer,
            platform_postal_address,
        }
    }

    /// The Postal Address `caller`, the owner, prints in their Issue Emails.
    async fn postal_address(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<PostalAddress, SendIssueError> {
        if caller.account.role().is_staff() {
            return self.platform_postal_address.clone().ok_or(
                SendIssueError::MissingPostalAddress(
                    "set issues.platform_postal_address to send from a staff-owned newsletter",
                ),
            );
        }
        self.datastore
            .postal_address_of(&caller.account.id())
            .await?
            .ok_or(SendIssueError::MissingPostalAddress(
                "add a postal address to your publisher profile",
            ))
    }

    /// The Newsletter, if it exists and `caller` may manage it.
    async fn managed(
        &self,
        caller: &AuthenticatedAccount,
        id: &NewsletterId,
    ) -> Result<Option<Newsletter>, anyhow::Error> {
        Ok(self
            .datastore
            .find_newsletter(id)
            .await?
            .filter(|newsletter| may_manage(caller, newsletter)))
    }

    /// The Newsletter and its Draft Issue, ready to be changed by `caller`.
    async fn writable(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<(Newsletter, Issue), EditIssueError> {
        let newsletter = self
            .managed(caller, newsletter_id)
            .await?
            .ok_or(EditIssueError::NotFound)?;
        let issue = self
            .datastore
            .find(newsletter_id, id)
            .await?
            .ok_or(EditIssueError::NotFound)?;
        if !may_write(caller) {
            return Err(EditIssueError::Forbidden);
        }
        if newsletter.status() == NewsletterStatus::Deleted {
            return Err(EditIssueError::NewsletterDeleted);
        }
        Ok((newsletter, issue))
    }
}

/// The standing the datastore re-checks under lock for a Publisher's write. Staff have none.
fn expected_standing(caller: &AuthenticatedAccount) -> Option<&PublisherStanding> {
    if caller.account.role().is_staff() {
        None
    } else {
        caller.publisher.as_ref()
    }
}

fn event(caller: &AuthenticatedAccount, action: AuditAction, issue: &Issue) -> AuditEvent {
    AuditEvent::now(caller.actor(), action, Resource::issue(issue.id()))
        .with_detail("newsletter_id", issue.newsletter_id().as_uuid().to_string())
}

fn changed_concurrently() -> anyhow::Error {
    anyhow!("the issue kept changing while it was being written")
}

impl<D: IssueDatastorePort, R: IssueRendererPort> IssueServicePort for IssueService<D, R> {
    async fn send(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
        expected: IssueVersion,
    ) -> Result<Issue, SendIssueError> {
        for _ in 0..ATTEMPTS {
            let newsletter = self
                .managed(caller, newsletter_id)
                .await?
                .ok_or(SendIssueError::NotFound)?;
            let mut issue = self
                .datastore
                .find(newsletter_id, id)
                .await?
                .ok_or(SendIssueError::NotFound)?;
            if newsletter.owner_id() != &caller.account.id() {
                return Err(SendIssueError::NotOwner);
            }
            if !may_publish(caller) {
                return Err(SendIssueError::Forbidden);
            }
            match newsletter.status() {
                NewsletterStatus::Published => {}
                NewsletterStatus::Deleted => return Err(SendIssueError::NewsletterDeleted),
                _ => return Err(SendIssueError::NewsletterNotPublished),
            }
            if issue.status() != IssueStatus::Draft {
                return Err(SendIssueError::NotDraft(issue.status()));
            }
            if issue.version() != expected {
                return Err(SendIssueError::Stale {
                    expected: expected.get(),
                    current: issue.version().get(),
                });
            }
            let postal_address = self.postal_address(caller).await?;
            let rendition = self.renderer.render(issue.body())?;
            let read = issue.clone();
            issue
                .begin_sending(
                    rendition,
                    postal_address,
                    Stamp {
                        at: Utc::now(),
                        by: caller.account.id(),
                    },
                )
                .map_err(|e| SendIssueError::NotDraft(e.0))?;
            match self
                .datastore
                .send(
                    &issue,
                    &read,
                    newsletter.owner_id(),
                    expected_standing(caller),
                    &event(caller, AuditAction::IssueSent, &issue),
                )
                .await
            {
                Ok(()) => return Ok(issue),
                Err(SaveIssueError::StandingChanged) => return Err(SendIssueError::Forbidden),
                Err(SaveIssueError::NewsletterDeleted) => {
                    return Err(SendIssueError::NewsletterDeleted);
                }
                Err(SaveIssueError::NewsletterNotPublished) => {
                    return Err(SendIssueError::NewsletterNotPublished);
                }
                // Read again: the next read reports what changed (NotDraft or Stale).
                Err(SaveIssueError::Changed) => {}
                Err(SaveIssueError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    async fn cancel(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<Issue, CancelIssueError> {
        for _ in 0..ATTEMPTS {
            let newsletter = self
                .managed(caller, newsletter_id)
                .await?
                .ok_or(CancelIssueError::NotFound)?;
            let mut issue = self
                .datastore
                .find(newsletter_id, id)
                .await?
                .ok_or(CancelIssueError::NotFound)?;
            if !may_write(caller) {
                return Err(CancelIssueError::Forbidden);
            }
            let read = issue.clone();
            issue
                .cancel(Stamp {
                    at: Utc::now(),
                    by: caller.account.id(),
                })
                .map_err(|e| CancelIssueError::NotSent(e.0))?;
            // Not atomic with the write below, and it need not be: a pending email may already
            // be in flight, so the last one can always go out just as the Cancel lands.
            if read.status() == IssueStatus::Sent
                && self
                    .datastore
                    .delivery(newsletter_id, id)
                    .await?
                    .is_none_or(|counts| counts.pending == 0)
            {
                return Err(CancelIssueError::NothingPending);
            }
            match self
                .datastore
                .update(
                    &issue,
                    &read,
                    newsletter.owner_id(),
                    expected_standing(caller),
                    &event(caller, AuditAction::IssueCancelled, &issue),
                )
                .await
            {
                Ok(()) => return Ok(issue),
                Err(SaveIssueError::StandingChanged) => return Err(CancelIssueError::Forbidden),
                Err(SaveIssueError::NewsletterDeleted) => {
                    return Err(CancelIssueError::NewsletterDeleted);
                }
                // The fan-out finished it meanwhile (Sent), or another Cancel landed.
                Err(SaveIssueError::Changed | SaveIssueError::NewsletterNotPublished) => {}
                Err(SaveIssueError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    async fn create(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        req: CreateIssue,
    ) -> Result<Issue, CreateIssueError> {
        let newsletter = self
            .managed(caller, newsletter_id)
            .await?
            .ok_or(CreateIssueError::NotFound)?;
        if !may_write(caller) {
            return Err(CreateIssueError::Forbidden);
        }
        if newsletter.status() == NewsletterStatus::Deleted {
            return Err(CreateIssueError::NewsletterDeleted);
        }
        let issue = Issue::draft(
            *newsletter_id,
            req.subject,
            req.body,
            Stamp {
                at: Utc::now(),
                by: caller.account.id(),
            },
        );
        match self
            .datastore
            .insert(
                &issue,
                newsletter.owner_id(),
                expected_standing(caller),
                &event(caller, AuditAction::IssueCreated, &issue),
            )
            .await
        {
            Ok(()) => Ok(issue),
            Err(SaveIssueError::StandingChanged) => Err(CreateIssueError::Forbidden),
            Err(SaveIssueError::NewsletterDeleted) => Err(CreateIssueError::NewsletterDeleted),
            Err(SaveIssueError::Changed | SaveIssueError::NewsletterNotPublished) => {
                Err(anyhow!("a new issue cannot have changed status before it was stored").into())
            }
            Err(SaveIssueError::Unknown(e)) => Err(e.into()),
        }
    }

    async fn edit(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
        expected: IssueVersion,
        changes: IssueChanges,
    ) -> Result<Issue, EditIssueError> {
        for _ in 0..ATTEMPTS {
            let (newsletter, mut issue) = self.writable(caller, newsletter_id, id).await?;
            let read = issue.clone();
            let changed = issue
                .edit(changes.clone())
                .map_err(|e| EditIssueError::NotDraft(e.0))?;
            // Checked after the status, so an Issue Sent meanwhile says so. Checked before
            // "nothing changed", so a stale caller always learns it is stale.
            if read.version() != expected {
                return Err(EditIssueError::Stale {
                    expected: expected.get(),
                    current: read.version().get(),
                });
            }
            if changed.is_empty() {
                return Ok(issue);
            }
            let audit = event(caller, AuditAction::IssueUpdated, &issue)
                .with_detail("fields", changed.join(","));
            match self
                .datastore
                .update(
                    &issue,
                    &read,
                    newsletter.owner_id(),
                    expected_standing(caller),
                    &audit,
                )
                .await
            {
                Ok(()) => return Ok(issue),
                Err(SaveIssueError::StandingChanged) => return Err(EditIssueError::Forbidden),
                Err(SaveIssueError::NewsletterDeleted) => {
                    return Err(EditIssueError::NewsletterDeleted);
                }
                // Read again: it was Sent, or changed by someone else, which the next read
                // reports as NotDraft or Stale.
                // An Issue write needs no Published Newsletter, so this cannot come back here.
                Err(SaveIssueError::Changed | SaveIssueError::NewsletterNotPublished) => {}
                Err(SaveIssueError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    async fn delete(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<(), EditIssueError> {
        for _ in 0..ATTEMPTS {
            let (newsletter, issue) = self.writable(caller, newsletter_id, id).await?;
            issue
                .ensure_deletable()
                .map_err(|e| EditIssueError::NotDraft(e.0))?;
            match self
                .datastore
                .delete(
                    &issue,
                    newsletter.owner_id(),
                    expected_standing(caller),
                    &event(caller, AuditAction::IssueDeleted, &issue)
                        .with_detail("subject", issue.subject().as_ref()),
                )
                .await
            {
                Ok(()) => return Ok(()),
                Err(SaveIssueError::StandingChanged) => return Err(EditIssueError::Forbidden),
                Err(SaveIssueError::NewsletterDeleted) => {
                    return Err(EditIssueError::NewsletterDeleted);
                }
                // An Issue write needs no Published Newsletter, so this cannot come back here.
                Err(SaveIssueError::Changed | SaveIssueError::NewsletterNotPublished) => {}
                Err(SaveIssueError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(changed_concurrently().into())
    }

    async fn get(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<Issue, GetIssueError> {
        self.managed(caller, newsletter_id)
            .await?
            .ok_or(GetIssueError::NotFound)?;
        self.datastore
            .find(newsletter_id, id)
            .await?
            .ok_or(GetIssueError::NotFound)
    }

    async fn delivery(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        id: &IssueId,
    ) -> Result<DeliveryCounts, GetIssueError> {
        self.managed(caller, newsletter_id)
            .await?
            .ok_or(GetIssueError::NotFound)?;
        self.datastore
            .delivery(newsletter_id, id)
            .await?
            .ok_or(GetIssueError::NotFound)
    }

    async fn list(
        &self,
        caller: &AuthenticatedAccount,
        newsletter_id: &NewsletterId,
        page: Page,
    ) -> Result<Vec<Issue>, GetIssueError> {
        self.managed(caller, newsletter_id)
            .await?
            .ok_or(GetIssueError::NotFound)?;
        Ok(self.datastore.list(newsletter_id, page).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::IssueService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::SessionId;
    use crate::domain::access::ports::dto::authenticated_account::{
        AuthenticatedAccount, PublisherStanding,
    };
    use crate::domain::access::values::PostalAddress;
    use crate::domain::access::values::{AccountStatus, ReviewStatus, Role};
    use crate::domain::audit::{AuditAction, AuditEvent};
    use crate::domain::newsletter::entities::id::{IssueId, NewsletterId};
    use crate::domain::newsletter::entities::issue::{Issue, IssueChanges};
    use crate::domain::newsletter::entities::newsletter::{Newsletter, Stamp};
    use crate::domain::newsletter::ports::dto::issue::{
        CancelIssueError, CreateIssue, CreateIssueError, DeliveryCounts, EditIssueError,
        GetIssueError, SendIssueError,
    };
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::newsletter::ports::issue_datastore::{IssueDatastorePort, SaveIssueError};
    use crate::domain::newsletter::ports::issue_renderer::IssueRendererPort;
    use crate::domain::newsletter::ports::issue_service::IssueServicePort;
    use crate::domain::newsletter::values::description::Description;
    use crate::domain::newsletter::values::issue_body::IssueBody;
    use crate::domain::newsletter::values::issue_status::IssueStatus;
    use crate::domain::newsletter::values::issue_subject::IssueSubject;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::newsletter::values::rendition::Rendition;
    use crate::domain::newsletter::values::rendition::RenditionTooLarge;
    use crate::domain::newsletter::values::slug::Slug;
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;
    use claims::assert_matches;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct State {
        newsletters: Vec<Newsletter>,
        issues: Vec<Issue>,
        events: Vec<AuditEvent>,
        /// The review status the stored Profile of every owner has, when set.
        stored_standing: Option<ReviewStatus>,
        /// What each write was passed as `expected_standing`.
        standings: Vec<Option<ReviewStatus>>,
        /// Applied to the stored Issue just before the next update compares it, as if another
        /// editor's write landed between this edit's read and its write.
        concurrent_edit: Option<IssueChanges>,
        /// The Postal Address on each owner's Publisher Profile.
        postal_addresses: Vec<(AccountId, PostalAddress)>,
        /// How many of every Issue's emails are pending.
        pending: u64,
    }

    /// Renders the Body as it is, in a `<p>`.
    #[derive(Clone)]
    struct Verbatim;

    impl IssueRendererPort for Verbatim {
        fn render(&self, body: &IssueBody) -> Result<Rendition, RenditionTooLarge> {
            if body.as_ref() == "too large" {
                return Err(RenditionTooLarge(1));
            }
            Rendition::new(
                format!("<p>{}</p>", body.as_ref()),
                body.as_ref().to_string(),
            )
        }
    }

    #[derive(Clone, Default)]
    struct FakeDatastore {
        state: Arc<Mutex<State>>,
    }

    impl FakeDatastore {
        fn write(&self, expected: Option<&PublisherStanding>) -> Result<(), SaveIssueError> {
            let mut state = self.state.lock().unwrap();
            state.standings.push(expected.map(|s| s.review_status));
            match (expected, state.stored_standing) {
                (Some(expected), Some(stored)) if expected.review_status != stored => {
                    Err(SaveIssueError::StandingChanged)
                }
                _ => Ok(()),
            }
        }

        fn issues(&self) -> Vec<Issue> {
            self.state.lock().unwrap().issues.clone()
        }

        fn actions(&self) -> Vec<AuditAction> {
            let state = self.state.lock().unwrap();
            state.events.iter().map(AuditEvent::action).collect()
        }
    }

    impl IssueDatastorePort for FakeDatastore {
        async fn insert(
            &self,
            issue: &Issue,
            _owner: &AccountId,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<(), SaveIssueError> {
            self.write(expected_standing)?;
            let mut state = self.state.lock().unwrap();
            state.issues.push(issue.clone());
            state.events.push(event.clone());
            Ok(())
        }

        async fn update(
            &self,
            issue: &Issue,
            read: &Issue,
            _owner: &AccountId,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<(), SaveIssueError> {
            self.write(expected_standing)?;
            let mut state = self.state.lock().unwrap();
            if let Some(changes) = state.concurrent_edit.take() {
                let stored = state.issues.iter_mut().find(|i| i.id() == issue.id());
                stored.unwrap().edit(changes).unwrap();
            }
            let stored = state
                .issues
                .iter_mut()
                .find(|i| i.id() == read.id() && i.version() == read.version())
                .ok_or(SaveIssueError::Changed)?;
            *stored = issue.clone();
            state.events.push(event.clone());
            Ok(())
        }

        async fn send(
            &self,
            issue: &Issue,
            read: &Issue,
            owner: &AccountId,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<(), SaveIssueError> {
            {
                let state = self.state.lock().unwrap();
                let newsletter = state
                    .newsletters
                    .iter()
                    .find(|n| n.id() == issue.newsletter_id())
                    .unwrap();
                if newsletter.status() != NewsletterStatus::Published {
                    return Err(SaveIssueError::NewsletterNotPublished);
                }
            }
            self.update(issue, read, owner, expected_standing, event)
                .await
        }

        async fn postal_address_of(
            &self,
            owner: &AccountId,
        ) -> Result<Option<PostalAddress>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .postal_addresses
                .iter()
                .find(|(account, _)| account == owner)
                .map(|(_, address)| address.clone()))
        }

        async fn find_by_id(&self, id: &IssueId) -> Result<Option<Issue>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.issues.iter().find(|i| i.id() == id).cloned())
        }

        async fn delete(
            &self,
            issue: &Issue,
            _owner: &AccountId,
            expected_standing: Option<&PublisherStanding>,
            event: &AuditEvent,
        ) -> Result<(), SaveIssueError> {
            self.write(expected_standing)?;
            let mut state = self.state.lock().unwrap();
            let before = state.issues.len();
            state
                .issues
                .retain(|i| !(i.id() == issue.id() && i.status() == IssueStatus::Draft));
            if state.issues.len() == before {
                return Err(SaveIssueError::Changed);
            }
            state.events.push(event.clone());
            Ok(())
        }

        async fn find_newsletter(
            &self,
            id: &NewsletterId,
        ) -> Result<Option<Newsletter>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.newsletters.iter().find(|n| n.id() == id).cloned())
        }

        async fn find(
            &self,
            newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<Option<Issue>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .issues
                .iter()
                .find(|i| i.id() == id && i.newsletter_id() == newsletter_id)
                .cloned())
        }

        /// Ten were owed, whichever Issue it is.
        async fn delivery(
            &self,
            newsletter_id: &NewsletterId,
            id: &IssueId,
        ) -> Result<Option<DeliveryCounts>, anyhow::Error> {
            let pending = self.state.lock().unwrap().pending;
            Ok(self.find(newsletter_id, id).await?.map(|_| DeliveryCounts {
                audience: 10,
                pending,
                ..Default::default()
            }))
        }

        async fn list(
            &self,
            newsletter_id: &NewsletterId,
            _page: Page,
        ) -> Result<Vec<Issue>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .issues
                .iter()
                .rev()
                .filter(|i| i.newsletter_id() == newsletter_id)
                .cloned()
                .collect())
        }
    }

    struct Fixture {
        store: FakeDatastore,
        service: IssueService<FakeDatastore, Verbatim>,
    }

    fn fixture() -> Fixture {
        fixture_with(Some(
            PostalAddress::new("Jarida, PO Box 1, Nairobi").unwrap(),
        ))
    }

    fn fixture_with(platform_postal_address: Option<PostalAddress>) -> Fixture {
        let store = FakeDatastore::default();
        Fixture {
            service: IssueService::new(store.clone(), Verbatim, platform_postal_address),
            store,
        }
    }

    fn caller(role: Role, review_status: Option<ReviewStatus>) -> AuthenticatedAccount {
        AuthenticatedAccount {
            account: Account::restore(
                AccountId::new(),
                EmailAddress::new("someone@example.com").unwrap(),
                role,
                AccountStatus::Active,
            ),
            session_id: SessionId::new(),
            publisher: review_status.map(|review_status| PublisherStanding { review_status }),
        }
    }

    fn publisher(status: ReviewStatus) -> AuthenticatedAccount {
        caller(Role::Publisher, Some(status))
    }

    fn admin() -> AuthenticatedAccount {
        caller(Role::Admin, None)
    }

    /// A Newsletter owned by `owner`, stored.
    fn newsletter_of(f: &Fixture, owner: &AuthenticatedAccount) -> NewsletterId {
        let name = NewsletterName::new("Weekly Rust").unwrap();
        let newsletter = Newsletter::draft(
            name.clone(),
            Slug::from_name(&name),
            Description::new("Rust news").unwrap(),
            owner.account.id(),
        );
        let id = *newsletter.id();
        f.store.state.lock().unwrap().newsletters.push(newsletter);
        id
    }

    /// `owner`'s Newsletter, Published, with a Postal Address on `owner`'s Profile.
    fn published_newsletter_of(f: &Fixture, owner: &AuthenticatedAccount) -> NewsletterId {
        let id = newsletter_of(f, owner);
        let mut state = f.store.state.lock().unwrap();
        let newsletter = state
            .newsletters
            .iter_mut()
            .find(|n| n.id() == &id)
            .unwrap();
        newsletter
            .publish(owner.account.id(), chrono::Utc::now())
            .unwrap();
        state.postal_addresses.push((
            owner.account.id(),
            PostalAddress::new("1 Main St, Nairobi").unwrap(),
        ));
        id
    }

    async fn draft_in(f: &Fixture, by: &AuthenticatedAccount, newsletter: &NewsletterId) -> Issue {
        f.service
            .create(by, newsletter, request("First"))
            .await
            .unwrap()
    }

    fn request(subject: &str) -> CreateIssue {
        CreateIssue {
            subject: IssueSubject::new(subject).unwrap(),
            body: IssueBody::new("Hello").unwrap(),
        }
    }

    fn new_subject(subject: &str) -> IssueChanges {
        IssueChanges {
            subject: Some(IssueSubject::new(subject).unwrap()),
            body: None,
        }
    }

    #[tokio::test]
    async fn a_publisher_writes_a_draft_in_their_own_newsletter() {
        let f = fixture();
        let me = publisher(ReviewStatus::NotSubmitted);
        let newsletter = newsletter_of(&f, &me);

        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();

        assert_eq!(issue.status(), IssueStatus::Draft);
        assert_eq!(issue.created().by, me.account.id());
        assert_eq!(f.store.issues(), [issue]);
        assert_eq!(f.store.actions(), [AuditAction::IssueCreated]);
        assert_eq!(
            f.store.state.lock().unwrap().standings,
            [Some(ReviewStatus::NotSubmitted)]
        );
    }

    #[tokio::test]
    async fn staff_write_issues_on_a_publishers_newsletter_without_a_standing_check() {
        let f = fixture();
        let owner = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &owner);
        let staff = admin();

        let issue = f
            .service
            .create(&staff, &newsletter, request("First"))
            .await
            .unwrap();
        f.service
            .edit(
                &staff,
                &newsletter,
                issue.id(),
                issue.version(),
                new_subject("Edited"),
            )
            .await
            .unwrap();

        assert_eq!(f.store.state.lock().unwrap().standings, [None, None]);
    }

    #[tokio::test]
    async fn another_publishers_newsletter_and_its_issues_are_not_found() {
        let f = fixture();
        let owner = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &owner);
        let issue = f
            .service
            .create(&owner, &newsletter, request("Theirs"))
            .await
            .unwrap();
        let other = publisher(ReviewStatus::Verified);

        assert_matches!(
            f.service.create(&other, &newsletter, request("Mine")).await,
            Err(CreateIssueError::NotFound)
        );
        assert_matches!(
            f.service.get(&other, &newsletter, issue.id()).await,
            Err(GetIssueError::NotFound)
        );
        assert_matches!(
            f.service
                .list(&other, &newsletter, Page::new(1, 10).unwrap())
                .await,
            Err(GetIssueError::NotFound)
        );
        assert_matches!(
            f.service
                .edit(
                    &other,
                    &newsletter,
                    issue.id(),
                    issue.version(),
                    new_subject("x")
                )
                .await,
            Err(EditIssueError::NotFound)
        );
        assert_matches!(
            f.service.delete(&other, &newsletter, issue.id()).await,
            Err(EditIssueError::NotFound)
        );
    }

    #[tokio::test]
    async fn a_suspended_publisher_may_only_read() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();
        let suspended = AuthenticatedAccount {
            publisher: Some(PublisherStanding {
                review_status: ReviewStatus::Suspended,
            }),
            ..me.clone()
        };

        assert_matches!(
            f.service
                .create(&suspended, &newsletter, request("Second"))
                .await,
            Err(CreateIssueError::Forbidden)
        );
        assert_matches!(
            f.service
                .edit(
                    &suspended,
                    &newsletter,
                    issue.id(),
                    issue.version(),
                    new_subject("x")
                )
                .await,
            Err(EditIssueError::Forbidden)
        );
        assert_matches!(
            f.service.delete(&suspended, &newsletter, issue.id()).await,
            Err(EditIssueError::Forbidden)
        );
        assert!(
            f.service
                .get(&suspended, &newsletter, issue.id())
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn a_standing_changed_under_lock_is_forbidden() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        f.store.state.lock().unwrap().stored_standing = Some(ReviewStatus::Suspended);

        assert_matches!(
            f.service.create(&me, &newsletter, request("First")).await,
            Err(CreateIssueError::Forbidden)
        );
        assert!(f.store.issues().is_empty());
    }

    #[tokio::test]
    async fn a_deleted_newsletters_issues_cannot_be_written() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();
        f.store.state.lock().unwrap().newsletters[0]
            .delete(me.account.id(), chrono::Utc::now())
            .unwrap();

        assert_matches!(
            f.service.create(&me, &newsletter, request("Second")).await,
            Err(CreateIssueError::NewsletterDeleted)
        );
        assert_matches!(
            f.service
                .edit(
                    &me,
                    &newsletter,
                    issue.id(),
                    issue.version(),
                    new_subject("x")
                )
                .await,
            Err(EditIssueError::NewsletterDeleted)
        );
        assert!(f.service.get(&me, &newsletter, issue.id()).await.is_ok());
    }

    #[tokio::test]
    async fn editing_changes_a_draft_and_audits_the_fields() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();

        let edited = f
            .service
            .edit(
                &me,
                &newsletter,
                issue.id(),
                issue.version(),
                new_subject("Edited"),
            )
            .await
            .unwrap();
        let unchanged = f
            .service
            .edit(
                &me,
                &newsletter,
                issue.id(),
                edited.version(),
                new_subject("Edited"),
            )
            .await
            .unwrap();

        assert_eq!(edited.subject().as_ref(), "Edited");
        assert_eq!(unchanged, edited);
        assert_eq!(
            f.store.actions(),
            [AuditAction::IssueCreated, AuditAction::IssueUpdated]
        );
        let state = f.store.state.lock().unwrap();
        assert_eq!(
            state.events[1].details().get("fields").map(String::as_str),
            Some("subject")
        );
    }

    /// Two editors read the same Draft. The one whose write lands second is refused as Stale,
    /// writes nothing, and the first editor's change stays: a stale full-body save never
    /// overwrites a change its sender did not see.
    #[tokio::test]
    async fn a_concurrent_edit_is_refused_as_stale() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();
        f.store.state.lock().unwrap().concurrent_edit = Some(IssueChanges {
            subject: None,
            body: Some(IssueBody::new("Their body").unwrap()),
        });

        let result = f
            .service
            .edit(
                &me,
                &newsletter,
                issue.id(),
                issue.version(),
                IssueChanges {
                    subject: Some(IssueSubject::new("My subject").unwrap()),
                    body: Some(issue.body().clone()),
                },
            )
            .await;

        assert_matches!(
            result,
            Err(EditIssueError::Stale {
                expected: 1,
                current: 2
            })
        );
        let stored = f.store.issues();
        assert_eq!(stored[0].body().as_ref(), "Their body");
        assert_eq!(stored[0].subject().as_ref(), "First");
    }

    /// A caller that read an older version is refused even when its change would be a no-op.
    #[tokio::test]
    async fn an_edit_naming_an_old_version_is_refused() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();
        let edited = f
            .service
            .edit(
                &me,
                &newsletter,
                issue.id(),
                issue.version(),
                new_subject("Second"),
            )
            .await
            .unwrap();
        assert_eq!(edited.version().get(), 2);

        assert_matches!(
            f.service
                .edit(
                    &me,
                    &newsletter,
                    issue.id(),
                    issue.version(),
                    new_subject("Second")
                )
                .await,
            Err(EditIssueError::Stale {
                expected: 1,
                current: 2
            })
        );
        assert_eq!(f.store.actions().len(), 2);
    }

    #[tokio::test]
    async fn only_a_draft_can_be_edited_or_deleted() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();
        {
            let mut state = f.store.state.lock().unwrap();
            state.issues[0]
                .begin_sending(
                    Rendition::new("<p>Hello</p>".into(), "Hello".into()).unwrap(),
                    crate::domain::access::values::PostalAddress::new("1 Main Street").unwrap(),
                    Stamp {
                        at: chrono::Utc::now(),
                        by: me.account.id(),
                    },
                )
                .unwrap();
        }

        assert_matches!(
            f.service
                .edit(
                    &me,
                    &newsletter,
                    issue.id(),
                    issue.version(),
                    new_subject("x")
                )
                .await,
            Err(EditIssueError::NotDraft(IssueStatus::Sending))
        );
        assert_matches!(
            f.service.delete(&me, &newsletter, issue.id()).await,
            Err(EditIssueError::NotDraft(IssueStatus::Sending))
        );
    }

    #[tokio::test]
    async fn deleting_a_draft_removes_it() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let issue = f
            .service
            .create(&me, &newsletter, request("First"))
            .await
            .unwrap();

        f.service
            .delete(&me, &newsletter, issue.id())
            .await
            .unwrap();

        assert!(f.store.issues().is_empty());
        assert_eq!(
            f.store.actions(),
            [AuditAction::IssueCreated, AuditAction::IssueDeleted]
        );
        assert_matches!(
            f.service.get(&me, &newsletter, issue.id()).await,
            Err(GetIssueError::NotFound)
        );
    }

    #[tokio::test]
    async fn the_owner_sends_a_draft_with_their_postal_address() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;

        let sent = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await
            .unwrap();

        assert_eq!(sent.status(), IssueStatus::Sending);
        assert_eq!(sent.version(), draft.version().next());
        assert_eq!(
            sent.postal_address().map(AsRef::<str>::as_ref),
            Some("1 Main St, Nairobi")
        );
        assert_eq!(sent.rendition().unwrap().html(), "<p>Hello</p>");
        assert_eq!(f.store.issues(), [sent]);
        assert_eq!(
            f.store.actions(),
            [AuditAction::IssueCreated, AuditAction::IssueSent]
        );
    }

    #[tokio::test]
    async fn staff_may_not_send_a_publishers_issue() {
        let f = fixture();
        let owner = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &owner);
        let draft = draft_in(&f, &owner, &newsletter).await;

        let result = f
            .service
            .send(&admin(), &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(result, Err(SendIssueError::NotOwner));
        assert_eq!(f.store.issues()[0].status(), IssueStatus::Draft);
    }

    #[tokio::test]
    async fn a_publisher_who_may_not_publish_may_not_send() {
        let f = fixture();
        let me = publisher(ReviewStatus::Rejected);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;

        let result = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(result, Err(SendIssueError::Forbidden));
    }

    #[tokio::test]
    async fn a_send_to_an_unpublished_newsletter_is_refused() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;

        let result = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(result, Err(SendIssueError::NewsletterNotPublished));
    }

    #[tokio::test]
    async fn a_send_without_a_postal_address_is_refused() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        f.store.state.lock().unwrap().postal_addresses.clear();
        let draft = draft_in(&f, &me, &newsletter).await;

        let result = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(result, Err(SendIssueError::MissingPostalAddress(_)));
        assert_eq!(f.store.issues()[0].status(), IssueStatus::Draft);
    }

    #[tokio::test]
    async fn staff_send_their_own_newsletter_with_the_platform_address_and_only_with_it() {
        let staff = admin();
        for (platform, expected) in [(Some("Jarida, PO Box 1, Nairobi"), true), (None, false)] {
            let f = fixture_with(platform.map(|p| PostalAddress::new(p).unwrap()));
            let newsletter = published_newsletter_of(&f, &staff);
            let draft = draft_in(&f, &staff, &newsletter).await;

            let result = f
                .service
                .send(&staff, &newsletter, draft.id(), draft.version())
                .await;

            if expected {
                assert_eq!(
                    result.unwrap().postal_address().map(AsRef::<str>::as_ref),
                    platform
                );
            } else {
                assert_matches!(result, Err(SendIssueError::MissingPostalAddress(_)));
            }
        }
    }

    #[tokio::test]
    async fn a_send_naming_an_old_version_is_refused_as_stale() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;
        f.service
            .edit(
                &me,
                &newsletter,
                draft.id(),
                draft.version(),
                new_subject("Edited"),
            )
            .await
            .unwrap();

        let result = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(
            result,
            Err(SendIssueError::Stale {
                expected: 1,
                current: 2
            })
        );
    }

    #[tokio::test]
    async fn a_body_too_large_to_email_is_refused() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = f
            .service
            .create(
                &me,
                &newsletter,
                CreateIssue {
                    subject: IssueSubject::new("Big").unwrap(),
                    body: IssueBody::new("too large").unwrap(),
                },
            )
            .await
            .unwrap();

        let result = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await;

        assert_matches!(result, Err(SendIssueError::TooLarge(_)));
    }

    #[tokio::test]
    async fn an_issue_is_sent_once() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;
        let sent = f
            .service
            .send(&me, &newsletter, draft.id(), draft.version())
            .await
            .unwrap();

        let again = f
            .service
            .send(&me, &newsletter, draft.id(), sent.version())
            .await;

        assert_matches!(again, Err(SendIssueError::NotDraft(IssueStatus::Sending)));
    }

    #[tokio::test]
    async fn staff_cancel_a_sending_issue_but_not_a_draft() {
        let f = fixture();
        let owner = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &owner);
        let draft = draft_in(&f, &owner, &newsletter).await;

        let early = f.service.cancel(&admin(), &newsletter, draft.id()).await;
        assert_matches!(early, Err(CancelIssueError::NotSent(IssueStatus::Draft)));

        f.service
            .send(&owner, &newsletter, draft.id(), draft.version())
            .await
            .unwrap();
        let cancelled = f
            .service
            .cancel(&admin(), &newsletter, draft.id())
            .await
            .unwrap();

        assert_eq!(cancelled.status(), IssueStatus::Cancelled);
        assert_eq!(
            f.store.actions(),
            [
                AuditAction::IssueCreated,
                AuditAction::IssueSent,
                AuditAction::IssueCancelled
            ]
        );
    }

    #[tokio::test]
    async fn a_sent_issue_is_cancelled_only_while_emails_are_pending() {
        for (pending, cancellable) in [(3, true), (0, false)] {
            let f = fixture();
            let me = publisher(ReviewStatus::Verified);
            let newsletter = published_newsletter_of(&f, &me);
            let draft = draft_in(&f, &me, &newsletter).await;
            f.service
                .send(&me, &newsletter, draft.id(), draft.version())
                .await
                .unwrap();
            {
                let mut state = f.store.state.lock().unwrap();
                state.issues[0].finish_sending().unwrap();
                state.pending = pending;
            }

            let result = f.service.cancel(&me, &newsletter, draft.id()).await;

            let stored = f.store.issues()[0].status();
            if cancellable {
                assert_eq!(result.unwrap().status(), IssueStatus::Cancelled);
                assert_eq!(stored, IssueStatus::Cancelled);
            } else {
                assert_matches!(result, Err(CancelIssueError::NothingPending));
                assert_eq!(stored, IssueStatus::Sent);
                assert!(!f.store.actions().contains(&AuditAction::IssueCancelled));
            }
        }
    }

    #[tokio::test]
    async fn only_those_who_manage_the_newsletter_see_its_delivery_counts() {
        let f = fixture();
        let me = publisher(ReviewStatus::Verified);
        let newsletter = published_newsletter_of(&f, &me);
        let draft = draft_in(&f, &me, &newsletter).await;

        for caller in [&me, &admin()] {
            let counts = f
                .service
                .delivery(caller, &newsletter, draft.id())
                .await
                .unwrap();
            assert_eq!(counts.audience, 10);
        }
        let other = publisher(ReviewStatus::Verified);
        assert_matches!(
            f.service.delivery(&other, &newsletter, draft.id()).await,
            Err(GetIssueError::NotFound)
        );
        assert_matches!(
            f.service.delivery(&me, &newsletter, &IssueId::new()).await,
            Err(GetIssueError::NotFound)
        );
    }
}
