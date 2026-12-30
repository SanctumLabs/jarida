/*!
Module `publisher_service` provides the canonical implementation of the [PublisherServicePort]:
how someone signs up as a Publisher and proves they own their Email Address, keeps their
Publisher Profile, and how Admins review, suspend and reinstate them.
*/

use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::publisher_profile::{
    ProfileChanges, PublisherProfile, ReviewRefused, WrongStatus,
};
use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::access_datastore::{
    AccessDatastorePort, ConsumeVerificationError, InsertPublisherError, RequestOutcome,
    SaveProfileError,
};
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::access::ports::dto::publisher::{
    GetPublisherError, ProfileError, PublisherDetail, RequestReviewError, ResendVerificationError,
    ReviewError, ReviewQueueError, SignUp, SignUpError, VerifyEmailError,
};
use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::access::values::{
    AccountStatus, Password, Reason, ReviewStatus, Role, VerificationExpiry,
    VerificationRequestLimit, VerificationToken,
};
use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::outbox::ports::message_tokens::MessageTokensPort;
use crate::domain::outbox::values::outbox_message::OutboxMessage;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};

/// Canonical implementation of the [PublisherServicePort], through which Publisher sign-up is
/// consumed.
#[derive(Debug, Clone)]
pub struct PublisherService<D, H, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    K: MessageTokensPort,
{
    datastore: D,
    hasher: H,
    message_tokens: K,
    request_limit: VerificationRequestLimit,
    verification_expiry: VerificationExpiry,
}

impl<D, H, K> PublisherService<D, H, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    K: MessageTokensPort,
{
    pub fn new(
        datastore: D,
        hasher: H,
        message_tokens: K,
        request_limit: VerificationRequestLimit,
        verification_expiry: VerificationExpiry,
    ) -> Self {
        Self {
            datastore,
            hasher,
            message_tokens,
            request_limit,
            verification_expiry,
        }
    }

    /// Forget the verification requests that no longer count towards the limit at `now`: those
    /// from before its period. Run periodically, so the request log stays bounded. Says how many
    /// were forgotten.
    pub async fn forget_old_verification_requests(
        &self,
        now: DateTime<Utc>,
    ) -> Result<u64, anyhow::Error> {
        self.datastore
            .delete_verification_requests_before(self.request_limit.period_start(&now))
            .await
    }

    /// Record a verification request for `email`, and say whether it is within the limit. Every
    /// request counts, whether or not the address has an Account.
    async fn record_request(&self, email: &EmailAddress) -> Result<RequestOutcome, anyhow::Error> {
        let now = Utc::now();
        self.datastore
            .record_verification_request(
                email,
                now,
                self.request_limit.period_start(&now),
                self.request_limit.requests(),
            )
            .await
    }

    /// Whether the Account is a Publisher still waiting to verify its Email Address.
    fn is_unverified_publisher(account: &Account) -> bool {
        account.role() == Role::Publisher && account.status() == AccountStatus::Unverified
    }

    /// The outbox message that owes `account`'s verification email, and the Verification Token
    /// derived from its id. The token is stored under the message's id with only its digest, so
    /// the relay finds it and derives the same token again when it sends.
    fn verification_message(
        &self,
        account: &Account,
    ) -> Result<(OutboxMessage<AccessOutbox>, VerificationToken), anyhow::Error> {
        let message = OutboxMessage::new(AccessOutbox::PublisherVerification {
            account_id: account.id(),
        });
        let derived = self.message_tokens.derive(&message.id());
        let token = VerificationToken::new(derived.as_str())
            .map_err(|_| anyhow::anyhow!("the derived verification token is not well formed"))?;
        Ok((message, token))
    }

    /// Replace the Unverified Publisher's Verification Token with a new one, and record the
    /// email that carries it, in one write. The relay sends it after the commit, so the caller
    /// never waits for the email provider.
    async fn renew(&self, account: &Account) -> Result<(), anyhow::Error> {
        let (message, token) = self.verification_message(account)?;
        let expires_at = self.verification_expiry.expires_at(&Utc::now());
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::PublisherVerificationResent,
            Resource::account(&account.id()),
        );
        self.datastore
            .replace_verification_token(&account.id(), &token, expires_at, &event, &message)
            .await
    }

    /// The caller's own Profile. Every Publisher Account has one, so its absence is a failure.
    async fn own_profile(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<PublisherProfile, anyhow::Error> {
        let id = caller.account.id();
        self.datastore
            .find_publisher_profile(&id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("publisher {} has no profile", id.as_uuid()))
    }

    /// The Publisher an Admin is reviewing, with their Profile, once the caller is known to be
    /// staff. An Account that is not a Publisher, or was removed, is not found.
    async fn find_reviewed(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(Account, PublisherProfile), ReviewError> {
        if !is_staff(caller) {
            return Err(ReviewError::Forbidden);
        }
        let account = self
            .datastore
            .find_account(id)
            .await?
            .filter(|a| a.role() == Role::Publisher && a.status() != AccountStatus::Removed)
            .ok_or(ReviewError::NotFound)?;
        let profile = self
            .datastore
            .find_publisher_profile(id)
            .await?
            .ok_or(ReviewError::NotFound)?;
        Ok((account, profile))
    }

    /// Read the reviewed Publisher, apply a review transition and build its Audit Event. Returns
    /// the version read, which the store must still find, so a review racing any other change is
    /// refused, never retried. With `viewed` (the Viewed Version of a verify or reject), the
    /// Profile read must be the one the Admin was shown: an Admin decides only on what they saw.
    async fn prepare_review(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        viewed: Option<u64>,
        action: AuditAction,
        reason: Option<&Reason>,
        transition: impl FnOnce(&mut PublisherProfile) -> Result<(), WrongStatus>,
    ) -> Result<PreparedReview, ReviewError> {
        let (_, mut profile) = self.find_reviewed(caller, id).await?;
        if viewed.is_some_and(|v| v != profile.version) {
            return Err(ReviewError::Changed);
        }
        transition(&mut profile).map_err(|_| ReviewError::WrongStatus)?;
        let read_version = profile.next_version();
        let mut event = AuditEvent::now(caller.actor(), action, Resource::account(id));
        if let Some(reason) = reason {
            event = event.with_detail("reason", reason.as_ref());
        }
        Ok(PreparedReview {
            profile,
            event,
            read_version,
        })
    }

    /// A review transition stored with [AccessDatastorePort::save_profile], with the email it
    /// owes the Publisher, `owed`, recorded in the same write.
    #[allow(clippy::too_many_arguments)]
    async fn review(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        viewed: Option<u64>,
        action: AuditAction,
        reason: Option<&Reason>,
        transition: impl FnOnce(&mut PublisherProfile) -> Result<(), WrongStatus>,
        owed: AccessOutbox,
    ) -> Result<PublisherProfile, ReviewError> {
        let review = self
            .prepare_review(caller, id, viewed, action, reason, transition)
            .await?;
        let message = OutboxMessage::new(owed);
        self.datastore
            .save_profile(
                &review.profile,
                &review.event,
                review.read_version,
                Some(&message),
            )
            .await
            .map_err(|e| refused_save(e, viewed))?;
        Ok(review.profile)
    }
}

/// A review transition ready to store.
struct PreparedReview {
    profile: PublisherProfile,
    event: AuditEvent,
    /// The version the Profile was read at.
    read_version: u64,
}

impl<D, H, K> PublisherServicePort for PublisherService<D, H, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    K: MessageTokensPort,
{
    #[tracing::instrument(name = "Sign up publisher", skip_all)]
    async fn sign_up(&self, req: &SignUp) -> Result<(), SignUpError> {
        let limited = self.record_request(&req.email).await? == RequestOutcome::Limited;

        let Some(existing) = self.datastore.find_account_by_email(&req.email).await? else {
            // The limit applies only to sending: a new address always gets its Account, even
            // when it asked for too many links already.
            let account = Account::unverified_publisher(req.email.clone());
            let profile = PublisherProfile::new(account.id(), req.display_name.clone());
            // Over the limit, the token is drawn at random and never mailed: no message owes it.
            let (message, token) = if limited {
                (None, VerificationToken::generate())
            } else {
                let (message, token) = self.verification_message(&account)?;
                (Some(message), token)
            };
            let event = AuditEvent::now(
                Actor::Account(account.id()),
                AuditAction::PublisherSignedUp,
                Resource::account(&account.id()),
            );
            let expires_at = self.verification_expiry.expires_at(&Utc::now());
            match self
                .datastore
                .insert_publisher(
                    &account,
                    &profile,
                    &token,
                    expires_at,
                    &event,
                    message.as_ref(),
                )
                .await
            {
                Ok(()) => {}
                // A concurrent sign-up of the same address stored its Account first, and
                // recorded its own link.
                Err(InsertPublisherError::EmailTaken) => {
                    tracing::debug!("the address signed up concurrently");
                }
                Err(InsertPublisherError::Unknown(e)) => return Err(e.into()),
            }
            return Ok(());
        };

        if limited {
            return Ok(());
        }
        if Self::is_unverified_publisher(&existing) {
            self.renew(&existing).await?;
        } else {
            // Every branch writes something, so how long sign-up takes says little about
            // whether the address has an Account; the handler answers before it ends anyway.
            let message = OutboxMessage::new(AccessOutbox::PublisherAlreadyRegistered {
                account_id: existing.id(),
            });
            self.datastore.enqueue_access_message(&message).await?;
        }
        Ok(())
    }

    #[tracing::instrument(name = "Verify publisher email", skip_all)]
    async fn verify_email(
        &self,
        token: &VerificationToken,
        password: &Password,
    ) -> Result<(), VerifyEmailError> {
        // Look the token up and check it before hashing. The token is a high-entropy secret, so
        // how long the lookup takes reveals nothing; hashing first would give anyone an
        // unauthenticated password hash per request, queued ahead of logins on the shared hasher.
        let stored = self
            .datastore
            .find_verification(token)
            .await?
            .ok_or(VerifyEmailError::UnknownToken)?;
        if stored.expires_at <= Utc::now() {
            return Err(VerifyEmailError::Expired);
        }
        let mut account = stored.account;
        account
            .verify_email()
            .map_err(|_| VerifyEmailError::UnknownToken)?;
        let hash = self.hasher.hash(password).await?;
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::PublisherEmailVerified,
            Resource::account(&account.id()),
        );
        match self
            .datastore
            .consume_verification(token, &account, &hash, &event)
            .await
        {
            Ok(()) => Ok(()),
            Err(ConsumeVerificationError::AlreadyUsed) => Err(VerifyEmailError::UnknownToken),
            Err(ConsumeVerificationError::Unknown(e)) => Err(VerifyEmailError::Unknown(e)),
        }
    }

    #[tracing::instrument(name = "Resend verification", skip_all)]
    async fn resend_verification(
        &self,
        email: &EmailAddress,
    ) -> Result<(), ResendVerificationError> {
        let limited = self.record_request(email).await? == RequestOutcome::Limited;
        let account = self.datastore.find_account_by_email(email).await?;
        if let Some(account) = account.filter(Self::is_unverified_publisher)
            && !limited
        {
            self.renew(&account).await?;
        }
        Ok(())
    }

    #[tracing::instrument(name = "Get publisher profile", skip_all)]
    async fn get_profile(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<PublisherProfile, ProfileError> {
        if !is_publisher(caller) {
            return Err(ProfileError::Forbidden);
        }
        Ok(self.own_profile(caller).await?)
    }

    #[tracing::instrument(name = "Update publisher profile", skip_all)]
    async fn update_profile(
        &self,
        caller: &AuthenticatedAccount,
        changes: ProfileChanges,
    ) -> Result<PublisherProfile, ProfileError> {
        if !is_publisher(caller) {
            return Err(ProfileError::Forbidden);
        }
        // An edit is not a review transition, so when another write stores the Profile between
        // the read and the save, the edit is applied once more to what it stored rather than
        // refused: whether it starts re-review depends on the new status.
        for _ in 0..2 {
            let mut profile = self.own_profile(caller).await?;
            let update = profile.update(changes.clone(), Utc::now());
            if update.changed_fields.is_empty() {
                return Ok(profile);
            }
            let read_version = profile.next_version();
            // Names only: the legal name is personal data.
            let event = AuditEvent::now(
                caller.actor(),
                AuditAction::PublisherProfileUpdated,
                Resource::account(&caller.account.id()),
            )
            .with_detail("fields", update.changed_fields.join(","));
            match self
                .datastore
                .save_profile(&profile, &event, read_version, None)
                .await
            {
                Ok(()) => return Ok(profile),
                Err(SaveProfileError::Changed) => {
                    tracing::debug!("the profile changed during the edit; applying again");
                }
                Err(SaveProfileError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(ProfileError::Conflict)
    }

    #[tracing::instrument(name = "Request publisher review", skip_all)]
    async fn request_review(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<PublisherProfile, RequestReviewError> {
        if !is_publisher(caller) {
            return Err(RequestReviewError::Forbidden);
        }
        let mut profile = self.own_profile(caller).await?;
        profile
            .request_review(Utc::now())
            .map_err(|refused| match refused {
                ReviewRefused::WrongStatus => RequestReviewError::WrongStatus,
                ReviewRefused::Missing(fields) => RequestReviewError::Missing(fields),
            })?;
        let read_version = profile.next_version();
        let event = AuditEvent::now(
            caller.actor(),
            AuditAction::PublisherReviewRequested,
            Resource::account(&caller.account.id()),
        );
        self.datastore
            .save_profile(&profile, &event, read_version, None)
            .await?;
        Ok(profile)
    }

    #[tracing::instrument(name = "Publisher review queue", skip_all)]
    async fn review_queue(
        &self,
        caller: &AuthenticatedAccount,
        status: Option<ReviewStatus>,
        page: Page,
    ) -> Result<Vec<PublisherProfile>, ReviewQueueError> {
        if !is_staff(caller) {
            return Err(ReviewQueueError::Forbidden);
        }
        Ok(self.datastore.list_review_queue(status, page).await?)
    }

    #[tracing::instrument(name = "Get publisher", skip_all)]
    async fn get_publisher(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<PublisherDetail, GetPublisherError> {
        if !is_staff(caller) {
            return Err(GetPublisherError::Forbidden);
        }
        self.datastore
            .find_publisher_detail(id)
            .await?
            .ok_or(GetPublisherError::NotFound)
    }

    #[tracing::instrument(name = "Verify publisher", skip_all)]
    async fn verify(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        viewed: u64,
    ) -> Result<PublisherProfile, ReviewError> {
        self.review(
            caller,
            id,
            Some(viewed),
            AuditAction::PublisherVerified,
            None,
            |p| p.verify(),
            AccessOutbox::PublisherVerified { account_id: *id },
        )
        .await
    }

    #[tracing::instrument(name = "Reject publisher", skip_all)]
    async fn reject(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        reason: &Reason,
        viewed: u64,
    ) -> Result<PublisherProfile, ReviewError> {
        self.review(
            caller,
            id,
            Some(viewed),
            AuditAction::PublisherRejected,
            Some(reason),
            |p| p.reject(),
            AccessOutbox::PublisherRejected {
                account_id: *id,
                reason: reason.clone(),
            },
        )
        .await
    }

    #[tracing::instrument(name = "Suspend publisher", skip_all)]
    async fn suspend(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
        reason: &Reason,
    ) -> Result<PublisherProfile, ReviewError> {
        let review = self
            .prepare_review(
                caller,
                id,
                None,
                AuditAction::PublisherSuspended,
                Some(reason),
                PublisherProfile::suspend,
            )
            .await?;
        let message = OutboxMessage::new(AccessOutbox::PublisherSuspended {
            account_id: *id,
            reason: reason.clone(),
        });
        let unpublished = self
            .datastore
            .suspend_publisher(
                &review.profile,
                &review.event,
                review.read_version,
                &message,
            )
            .await
            .map_err(|e| refused_save(e, None))?;
        tracing::info!(
            unpublished = unpublished.len(),
            "suspended a publisher and unpublished their newsletters"
        );
        Ok(review.profile)
    }

    #[tracing::instrument(name = "Reinstate publisher", skip_all)]
    async fn reinstate(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<PublisherProfile, ReviewError> {
        let now = Utc::now();
        self.review(
            caller,
            id,
            None,
            AuditAction::PublisherReinstated,
            None,
            |p| p.reinstate(now),
            AccessOutbox::PublisherReinstated { account_id: *id },
        )
        .await
    }
}

/// A review the store refused because another write stored the Profile since it was read. For a
/// verify or reject (with a Viewed Version) the Admin no longer sees what they decided on; for a
/// suspend or reinstate the status they acted from may have gone. Neither is retried.
fn refused_save(e: SaveProfileError, viewed: Option<u64>) -> ReviewError {
    match (e, viewed) {
        (SaveProfileError::Changed, Some(_)) => ReviewError::Changed,
        (SaveProfileError::Changed, None) => ReviewError::WrongStatus,
        (SaveProfileError::Unknown(e), _) => ReviewError::Unknown(e),
    }
}

fn is_publisher(caller: &AuthenticatedAccount) -> bool {
    caller.account.role() == Role::Publisher
}

fn is_staff(caller: &AuthenticatedAccount) -> bool {
    caller.account.role().is_staff()
}

#[cfg(test)]
mod tests {
    use super::PublisherService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::{LoginAttemptId, SessionId};
    use crate::domain::access::entities::publisher_profile::{
        Change, ProfileChanges, PublisherProfile,
    };
    use crate::domain::access::outbox::AccessOutbox;
    use crate::domain::access::ports::access_datastore::{
        AcceptInviteStoreError, AccessDatastorePort, ConsumeVerificationError, InsertOwnerError,
        InsertPublisherError, InviteDelivery, RemoveAccountStoreError, RequestOutcome,
        RotateOutcome, SaveInviteError, SaveProfileError, StartSessionError, StoredRefreshToken,
        StoredVerification, TakeOverSignUpError, UnpublishCause, VerificationDelivery,
    };
    use crate::domain::access::ports::access_tokens::{
        AccessClaims, AccessTokensPort, InvalidAccessToken,
    };
    use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
    use crate::domain::access::ports::dto::admin::ListedAccount;
    use crate::domain::access::ports::dto::authenticated_account::{
        AuthenticatedAccount, PublisherStanding,
    };
    use crate::domain::access::ports::dto::login_request::{LoginError, LoginRequest};
    use crate::domain::access::ports::dto::publisher::{
        GetPublisherError, ProfileError, PublisherDetail, RequestReviewError, ReviewError,
        ReviewQueueError, SignUp, VerifyEmailError,
    };
    use crate::domain::access::ports::password_hasher::PasswordHasherPort;
    use crate::domain::access::ports::publisher_service::PublisherServicePort;
    use crate::domain::access::service::AccessService;
    use crate::domain::access::values::PostalAddress;
    use crate::domain::access::values::{
        AccessToken, AccountStatus, DisplayName, InviteExpiry, InviteToken, IssuedAccessToken,
        LegalName, LoginRateLimit, Password, PasswordHash, PublisherDescription, Reason,
        RefreshToken, RefreshTokenLifetime, ReviewStatus, Role, VerificationExpiry,
        VerificationRequestLimit, VerificationToken, Website,
    };
    use crate::domain::audit::{Actor, AuditAction, AuditEvent};
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::newsletter::ports::subscription_datastore::NewsletterSummary;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::outbox::ports::message_tokens::{DerivedToken, MessageTokensPort};
    use crate::domain::outbox::values::ids::OutboxMessageId;
    use crate::domain::outbox::values::outbox_message::OutboxMessage;
    use crate::domain::shared::ids::{AccountId, NewsletterId};
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_matches, assert_ok};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct StoredVerificationToken {
        /// The id of the outbox message that owes its email, or an id of its own when none does.
        id: uuid::Uuid,
        account_id: AccountId,
        token: VerificationToken,
        expires_at: DateTime<Utc>,
        used: bool,
        replaced: bool,
    }

    /// A concurrent write to one Profile: the change it makes to whatever is stored.
    struct RacingSave {
        account_id: AccountId,
        change: Box<dyn FnOnce(&mut PublisherProfile) + Send>,
    }

    impl std::fmt::Debug for RacingSave {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("RacingSave")
                .field("account_id", &self.account_id)
                .finish_non_exhaustive()
        }
    }

    #[derive(Debug, Default)]
    struct State {
        accounts: Vec<Account>,
        hashes: Vec<(AccountId, PasswordHash)>,
        profiles: Vec<PublisherProfile>,
        tokens: Vec<StoredVerificationToken>,
        attempts: Vec<(EmailAddress, DateTime<Utc>, bool)>,
        audit: Vec<AuditEvent>,
        requests: Vec<(EmailAddress, DateTime<Utc>)>,
        created_at: Vec<(AccountId, DateTime<Utc>)>,
        /// Each Newsletter with its owning Account.
        newsletters: Vec<(AccountId, NewsletterSummary)>,
        /// Writes a concurrent request stores, one before each of the next Profile saves.
        racing_saves: Vec<RacingSave>,
        /// Whether a concurrent resend replaces the Account's tokens just before the next
        /// verification is consumed.
        resend_before_next_consume: bool,
        /// The outbox messages recorded, oldest first.
        outbox: Vec<(OutboxMessageId, AccessOutbox)>,
    }

    fn same_email(a: &EmailAddress, b: &EmailAddress) -> bool {
        a.as_ref().eq_ignore_ascii_case(b.as_ref())
    }

    /// In-memory adapter for [AccessDatastorePort], with only what Publisher sign-up and the
    /// login it is checked against use. Everything is behind one lock, so each method is atomic,
    /// as a transaction is.
    #[derive(Debug, Clone, Default)]
    struct InMemoryAccessDatastore {
        state: Arc<Mutex<State>>,
    }

    impl InMemoryAccessDatastore {
        fn with_account(&self, account: &Account, password: &str) {
            let mut state = self.state.lock().unwrap();
            state.accounts.push(account.clone());
            state
                .hashes
                .push((account.id(), PasswordHash::new(format!("hash:{password}"))));
        }

        fn accounts(&self) -> Vec<Account> {
            self.state.lock().unwrap().accounts.clone()
        }

        fn profiles(&self) -> Vec<PublisherProfile> {
            self.state.lock().unwrap().profiles.clone()
        }

        fn audit(&self) -> Vec<AuditEvent> {
            self.state.lock().unwrap().audit.clone()
        }

        fn profile(&self, id: &AccountId) -> PublisherProfile {
            self.profiles()
                .into_iter()
                .find(|p| p.account_id == *id)
                .expect("the account has a profile")
        }

        fn with_profile(&self, profile: &PublisherProfile) {
            let mut state = self.state.lock().unwrap();
            state
                .profiles
                .retain(|p| p.account_id != profile.account_id);
            state.profiles.push(profile.clone());
        }

        fn with_newsletter(&self, owner: &AccountId, status: NewsletterStatus) -> NewsletterId {
            let id = NewsletterId::new();
            let summary = NewsletterSummary {
                id,
                name: NewsletterName::new(&format!("Newsletter {}", id.as_uuid())).unwrap(),
                status,
                purged: false,
            };
            self.state
                .lock()
                .unwrap()
                .newsletters
                .push((*owner, summary));
            id
        }

        fn newsletter_status(&self, id: NewsletterId) -> NewsletterStatus {
            let state = self.state.lock().unwrap();
            state
                .newsletters
                .iter()
                .find(|(_, n)| n.id == id)
                .unwrap()
                .1
                .status
        }

        /// Just before the next verification is consumed, a concurrent resend replaces every
        /// usable token of the Account, as it would between the lookup and the write.
        fn resend_before_next_consume(&self) {
            self.state.lock().unwrap().resend_before_next_consume = true;
        }

        /// Just before the next Profile save (the one after, for a second call), a concurrent
        /// write applies `change` to the stored Profile of `id` and stores it, bumping its
        /// version as every save does.
        fn before_next_profile_save(
            &self,
            id: &AccountId,
            change: impl FnOnce(&mut PublisherProfile) + Send + 'static,
        ) {
            self.state.lock().unwrap().racing_saves.push(RacingSave {
                account_id: *id,
                change: Box::new(change),
            });
        }

        /// Apply any racing write, then check under the lock that the stored Profile is still the
        /// version the caller read.
        fn check_version(
            state: &mut State,
            id: &AccountId,
            expected: u64,
        ) -> Result<(), SaveProfileError> {
            let racer = (!state.racing_saves.is_empty()).then(|| state.racing_saves.remove(0));
            let stored = state
                .profiles
                .iter_mut()
                .find(|p| p.account_id == *id)
                .ok_or_else(|| anyhow::anyhow!("no profile to save"))?;
            if let Some(racer) = racer {
                assert_eq!(
                    racer.account_id, *id,
                    "the racing write is for this profile"
                );
                (racer.change)(stored);
                stored.version += 1;
            }
            if stored.version != expected {
                return Err(SaveProfileError::Changed);
            }
            Ok(())
        }

        fn store_profile(state: &mut State, profile: &PublisherProfile) {
            for stored in state
                .profiles
                .iter_mut()
                .filter(|p| p.account_id == profile.account_id)
            {
                *stored = profile.clone();
            }
        }

        fn is_removed(state: &State, id: &AccountId) -> bool {
            state
                .accounts
                .iter()
                .any(|a| a.id() == *id && a.status() == AccountStatus::Removed)
        }

        /// The outbox messages recorded so far, oldest first.
        fn messages(&self) -> Vec<(OutboxMessageId, AccessOutbox)> {
            self.state.lock().unwrap().outbox.clone()
        }

        /// The emails owed so far, oldest first.
        fn sent(&self) -> Vec<AccessOutbox> {
            self.messages().into_iter().map(|(_, m)| m).collect()
        }

        /// The Verification Token the latest verification email carries: the one derived from
        /// its message id.
        fn last_token(&self) -> VerificationToken {
            let id = self
                .messages()
                .into_iter()
                .rev()
                .find_map(|(id, m)| {
                    matches!(m, AccessOutbox::PublisherVerification { .. }).then_some(id)
                })
                .expect("a verification email was recorded");
            verification_token_of(&id)
        }

        /// The ids the Verification Tokens are stored under, oldest first.
        fn token_ids(&self) -> Vec<uuid::Uuid> {
            self.state
                .lock()
                .unwrap()
                .tokens
                .iter()
                .map(|t| t.id)
                .collect()
        }

        fn record(state: &mut State, message: &OutboxMessage<AccessOutbox>) {
            state.outbox.push((message.id(), message.payload().clone()));
        }

        fn request_count(&self) -> usize {
            self.state.lock().unwrap().requests.len()
        }

        fn token_count(&self) -> usize {
            self.state.lock().unwrap().tokens.len()
        }

        /// Every token expired an hour ago.
        fn expire_tokens(&self) {
            for token in &mut self.state.lock().unwrap().tokens {
                token.expires_at = Utc::now() - TimeDelta::hours(1);
            }
        }
    }

    impl AccessDatastorePort for InMemoryAccessDatastore {
        async fn find_verification_for_delivery(
            &self,
            _: uuid::Uuid,
            _: &VerificationToken,
        ) -> Result<Option<VerificationDelivery>, anyhow::Error> {
            unimplemented!("the services do not read Verification Tokens for delivery")
        }

        async fn find_invite_for_delivery(
            &self,
            _: uuid::Uuid,
            _: &InviteToken,
        ) -> Result<Option<InviteDelivery>, anyhow::Error> {
            unimplemented!("the services do not read Invites for delivery yet")
        }

        async fn find_account_by_email(
            &self,
            email: &EmailAddress,
        ) -> Result<Option<Account>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .accounts
                .iter()
                .find(|a| same_email(a.email(), email))
                .cloned())
        }

        async fn find_account(&self, id: &AccountId) -> Result<Option<Account>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.accounts.iter().find(|a| a.id() == *id).cloned())
        }

        async fn find_password_hash(
            &self,
            id: &AccountId,
        ) -> Result<Option<PasswordHash>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .hashes
                .iter()
                .find(|(account, _)| account == id)
                .map(|(_, hash)| hash.clone()))
        }

        async fn list_accounts(&self) -> Result<Vec<ListedAccount>, anyhow::Error> {
            unimplemented!("a publisher never lists accounts")
        }

        async fn insert_owner(
            &self,
            _account: &Account,
            _hash: &PasswordHash,
            _event: &AuditEvent,
        ) -> Result<(), InsertOwnerError> {
            unreachable!("not used by publisher sign-up")
        }

        async fn delete_verification_requests_before(
            &self,
            before: DateTime<Utc>,
        ) -> Result<u64, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            let held = state.requests.len();
            state.requests.retain(|(_, at)| *at >= before);
            Ok((held - state.requests.len()) as u64)
        }

        async fn take_over_abandoned_sign_up(
            &self,
            _account: &Account,
            _token: &InviteToken,
            _invited_by: &AccountId,
            _expires_at: DateTime<Utc>,
            _now: DateTime<Utc>,
            _event: &AuditEvent,
            _message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), TakeOverSignUpError> {
            unreachable!("not used by publisher sign-up")
        }

        async fn save_invite(
            &self,
            _account: &Account,
            _read_status: Option<AccountStatus>,
            _token: &InviteToken,
            _invited_by: &AccountId,
            _expires_at: DateTime<Utc>,
            _event: &AuditEvent,
            _message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), SaveInviteError> {
            unreachable!("not used by publisher sign-up")
        }

        async fn revoke_invites(
            &self,
            _id: &AccountId,
            _event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn find_usable_invite(
            &self,
            _token: &InviteToken,
            _now: DateTime<Utc>,
        ) -> Result<Option<(crate::domain::access::entities::id::InviteId, Account)>, anyhow::Error>
        {
            unreachable!("not used by publisher sign-up")
        }

        async fn accept_invite(
            &self,
            _invite: crate::domain::access::entities::id::InviteId,
            _account: &Account,
            _hash: &PasswordHash,
            _event: &AuditEvent,
        ) -> Result<(), AcceptInviteStoreError> {
            unreachable!("not used by publisher sign-up")
        }

        async fn remove_account(
            &self,
            _account: &Account,
            _event: &AuditEvent,
        ) -> Result<(), RemoveAccountStoreError> {
            unreachable!("not used by publisher sign-up")
        }

        async fn set_password(
            &self,
            _id: &AccountId,
            _hash: &PasswordHash,
            _event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn record_login_attempt(
            &self,
            email: &EmailAddress,
            at: DateTime<Utc>,
            _prune_before: DateTime<Utc>,
        ) -> Result<LoginAttemptId, anyhow::Error> {
            self.state
                .lock()
                .unwrap()
                .attempts
                .push((email.clone(), at, false));
            Ok(LoginAttemptId::new())
        }

        async fn mark_login_attempt_succeeded(
            &self,
            _id: &LoginAttemptId,
        ) -> Result<(), anyhow::Error> {
            Ok(())
        }

        async fn find_login_failures(
            &self,
            email: &EmailAddress,
            since: DateTime<Utc>,
        ) -> Result<Vec<DateTime<Utc>>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .attempts
                .iter()
                .filter(|(e, at, ok)| same_email(e, email) && *at > since && !ok)
                .map(|(_, at, _)| *at)
                .collect())
        }

        async fn start_session(
            &self,
            _account_id: &AccountId,
            _verified: &PasswordHash,
            _session_id: &SessionId,
            _refresh_token: &RefreshToken,
            _expires_at: DateTime<Utc>,
            _event: &AuditEvent,
        ) -> Result<(), StartSessionError> {
            Ok(())
        }

        async fn find_refresh_token(
            &self,
            _token: &RefreshToken,
        ) -> Result<Option<StoredRefreshToken>, anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn rotate_refresh_token(
            &self,
            _old: &RefreshToken,
            _new: &RefreshToken,
            _expires_at: DateTime<Utc>,
        ) -> Result<RotateOutcome, anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn revoke_session(
            &self,
            _id: &SessionId,
            _event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn find_live_session_account(
            &self,
            _id: &SessionId,
        ) -> Result<Option<Account>, anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn insert_publisher(
            &self,
            account: &Account,
            profile: &PublisherProfile,
            token: &VerificationToken,
            expires_at: DateTime<Utc>,
            event: &AuditEvent,
            message: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), InsertPublisherError> {
            let mut state = self.state.lock().unwrap();
            if state
                .accounts
                .iter()
                .any(|a| same_email(a.email(), account.email()))
            {
                return Err(InsertPublisherError::EmailTaken);
            }
            state.accounts.push(account.clone());
            state.created_at.push((account.id(), Utc::now()));
            state.profiles.push(profile.clone());
            state.tokens.push(StoredVerificationToken {
                id: message.map_or_else(uuid::Uuid::new_v4, |m| m.id().as_uuid()),
                account_id: account.id(),
                token: token.clone(),
                expires_at,
                used: false,
                replaced: false,
            });
            state.audit.push(event.clone());
            if let Some(message) = message {
                Self::record(&mut state, message);
            }
            Ok(())
        }

        async fn find_verification(
            &self,
            token: &VerificationToken,
        ) -> Result<Option<StoredVerification>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let Some(stored) = state
                .tokens
                .iter()
                .find(|t| t.token == *token && !t.used && !t.replaced)
            else {
                return Ok(None);
            };
            Ok(state
                .accounts
                .iter()
                .find(|a| a.id() == stored.account_id)
                .map(|account| StoredVerification {
                    account: account.clone(),
                    expires_at: stored.expires_at,
                }))
        }

        async fn consume_verification(
            &self,
            token: &VerificationToken,
            account: &Account,
            hash: &PasswordHash,
            event: &AuditEvent,
        ) -> Result<(), ConsumeVerificationError> {
            let mut state = self.state.lock().unwrap();
            if std::mem::take(&mut state.resend_before_next_consume) {
                for t in state
                    .tokens
                    .iter_mut()
                    .filter(|t| t.account_id == account.id() && !t.used)
                {
                    t.replaced = true;
                }
            }
            if !state
                .tokens
                .iter()
                .any(|t| t.token == *token && !t.used && !t.replaced)
            {
                return Err(ConsumeVerificationError::AlreadyUsed);
            }
            let stored = state
                .accounts
                .iter_mut()
                .find(|a| a.id() == account.id())
                .filter(|a| a.status() == AccountStatus::Unverified)
                .ok_or(ConsumeVerificationError::AlreadyUsed)?;
            *stored = account.clone();
            state.hashes.push((account.id(), hash.clone()));
            for token in state
                .tokens
                .iter_mut()
                .filter(|t| t.account_id == account.id())
            {
                token.used = true;
            }
            state.audit.push(event.clone());
            Ok(())
        }

        async fn record_verification_request(
            &self,
            email: &EmailAddress,
            now: DateTime<Utc>,
            period_start: DateTime<Utc>,
            max: usize,
        ) -> Result<RequestOutcome, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            let made = state
                .requests
                .iter()
                .filter(|(e, at)| same_email(e, email) && *at >= period_start)
                .count();
            if made >= max {
                return Ok(RequestOutcome::Limited);
            }
            state.requests.push((email.clone(), now));
            Ok(RequestOutcome::Allowed)
        }

        async fn replace_verification_token(
            &self,
            id: &AccountId,
            token: &VerificationToken,
            expires_at: DateTime<Utc>,
            event: &AuditEvent,
            message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            let unverified = state
                .accounts
                .iter()
                .any(|a| a.id() == *id && a.status() == AccountStatus::Unverified);
            if !unverified {
                return Ok(());
            }
            state.audit.push(event.clone());
            for old in state.tokens.iter_mut().filter(|t| t.account_id == *id) {
                old.replaced = true;
            }
            state.tokens.push(StoredVerificationToken {
                id: message.id().as_uuid(),
                account_id: *id,
                token: token.clone(),
                expires_at,
                used: false,
                replaced: false,
            });
            Self::record(&mut state, message);
            Ok(())
        }

        async fn enqueue_access_message(
            &self,
            message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            Self::record(&mut self.state.lock().unwrap(), message);
            Ok(())
        }

        async fn find_publisher_profile(
            &self,
            id: &AccountId,
        ) -> Result<Option<PublisherProfile>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state.profiles.iter().find(|p| p.account_id == *id).cloned())
        }

        async fn find_publisher_detail(
            &self,
            id: &AccountId,
        ) -> Result<Option<PublisherDetail>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            if Self::is_removed(&state, id) {
                return Ok(None);
            }
            let Some(profile) = state.profiles.iter().find(|p| p.account_id == *id) else {
                return Ok(None);
            };
            let account = state.accounts.iter().find(|a| a.id() == *id).unwrap();
            let created_at = state
                .created_at
                .iter()
                .find(|(a, _)| a == id)
                .map(|(_, at)| *at)
                .unwrap();
            Ok(Some(PublisherDetail {
                profile: profile.clone(),
                email: account.email().clone(),
                created_at,
                newsletters: state
                    .newsletters
                    .iter()
                    .filter(|(owner, _)| owner == id)
                    .map(|(_, n)| n.clone())
                    .collect(),
            }))
        }

        async fn list_review_queue(
            &self,
            status: Option<ReviewStatus>,
            page: Page,
        ) -> Result<Vec<PublisherProfile>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let rank = |p: &PublisherProfile| match (status, p.review_status) {
                (Some(wanted), actual) => (wanted == actual).then_some(0),
                (None, ReviewStatus::AwaitingReReview) => Some(0),
                (None, ReviewStatus::AwaitingReview) => Some(1),
                (None, _) => None,
            };
            let mut queue: Vec<_> = state
                .profiles
                .iter()
                .filter(|p| !Self::is_removed(&state, &p.account_id))
                .filter_map(|p| {
                    rank(p).map(|r| (r, p.review_requested_at, p.account_id.as_uuid(), p))
                })
                .collect();
            queue.sort_by_key(|(rank, requested_at, id, _)| (*rank, *requested_at, *id));
            Ok(queue
                .into_iter()
                .skip(page.offset() as usize)
                .take(page.per_page() as usize)
                .map(|(_, _, _, p)| p.clone())
                .collect())
        }

        async fn save_profile(
            &self,
            profile: &PublisherProfile,
            event: &AuditEvent,
            expected_version: u64,
            message: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), SaveProfileError> {
            let mut state = self.state.lock().unwrap();
            Self::check_version(&mut state, &profile.account_id, expected_version)?;
            Self::store_profile(&mut state, profile);
            state.audit.push(event.clone());
            if let Some(message) = message {
                Self::record(&mut state, message);
            }
            Ok(())
        }

        async fn suspend_publisher(
            &self,
            profile: &PublisherProfile,
            event: &AuditEvent,
            expected_version: u64,
            message: &OutboxMessage<AccessOutbox>,
        ) -> Result<Vec<NewsletterId>, SaveProfileError> {
            let mut state = self.state.lock().unwrap();
            Self::check_version(&mut state, &profile.account_id, expected_version)?;
            Self::store_profile(&mut state, profile);
            state.audit.push(event.clone());
            Self::record(&mut state, message);
            let mut unpublished = Vec::new();
            for (owner, newsletter) in state.newsletters.iter_mut() {
                if *owner == profile.account_id && newsletter.status == NewsletterStatus::Published
                {
                    newsletter.status = NewsletterStatus::Unpublished;
                    unpublished.push(newsletter.id);
                }
            }
            for id in &unpublished {
                let unpublish = UnpublishCause::Suspended.event(event, id);
                state.audit.push(unpublish);
            }
            Ok(unpublished)
        }
    }

    #[derive(Debug, Clone, Default)]
    struct PlainHasher {
        hashed: Arc<AtomicUsize>,
    }

    impl PasswordHasherPort for PlainHasher {
        async fn hash(&self, password: &Password) -> Result<PasswordHash, anyhow::Error> {
            self.hashed.fetch_add(1, Ordering::SeqCst);
            Ok(PasswordHash::new(format!("hash:{}", password.expose())))
        }

        async fn verify(
            &self,
            password: &Password,
            hash: Option<&PasswordHash>,
        ) -> Result<bool, anyhow::Error> {
            Ok(hash.is_some_and(|h| h.as_ref() == format!("hash:{}", password.expose())))
        }
    }

    #[derive(Debug, Clone, Default)]
    struct FakeTokens;

    impl AccessTokensPort for FakeTokens {
        fn issue(
            &self,
            account_id: &AccountId,
            session_id: &SessionId,
            _now: DateTime<Utc>,
        ) -> Result<IssuedAccessToken, anyhow::Error> {
            Ok(IssuedAccessToken {
                token: AccessToken::new(format!(
                    "{}.{}",
                    account_id.as_uuid(),
                    session_id.as_uuid()
                )),
                expires_in_seconds: 900,
            })
        }

        fn verify(
            &self,
            _token: &str,
            _now: DateTime<Utc>,
        ) -> Result<AccessClaims, InvalidAccessToken> {
            Err(InvalidAccessToken)
        }
    }

    #[derive(Debug, Clone, Default)]
    struct NoMessageTokens;

    impl MessageTokensPort for NoMessageTokens {
        fn derive(&self, _id: &OutboxMessageId) -> DerivedToken {
            unreachable!("not used by publisher sign-up")
        }
    }

    /// Derives a well-formed token from the message id alone, so a test can recompute the token
    /// of any message the datastore recorded.
    #[derive(Debug, Clone, Default)]
    struct FakeMessageTokens;

    impl MessageTokensPort for FakeMessageTokens {
        fn derive(&self, id: &OutboxMessageId) -> DerivedToken {
            let simple = id.as_uuid().simple().to_string();
            DerivedToken::new(format!("{simple}{simple}"))
        }
    }

    /// The Verification Token the fake derives for `id`.
    fn verification_token_of(id: &OutboxMessageId) -> VerificationToken {
        VerificationToken::new(FakeMessageTokens.derive(id).as_str()).unwrap()
    }

    const PASSWORD: &str = "correct horse battery";

    struct Fixture {
        service: PublisherService<InMemoryAccessDatastore, PlainHasher, FakeMessageTokens>,
        datastore: InMemoryAccessDatastore,
        hasher: PlainHasher,
    }

    fn fixture() -> Fixture {
        let datastore = InMemoryAccessDatastore::default();
        let hasher = PlainHasher::default();
        let service = PublisherService::new(
            datastore.clone(),
            hasher.clone(),
            FakeMessageTokens,
            VerificationRequestLimit::new(3, 60).unwrap(),
            VerificationExpiry::from_hours(24).unwrap(),
        );
        Fixture {
            service,
            datastore,
            hasher,
        }
    }

    fn email() -> EmailAddress {
        EmailAddress::new("grace@example.com").unwrap()
    }

    fn sign_up_request() -> SignUp {
        SignUp {
            email: email(),
            display_name: DisplayName::new("Grace").unwrap(),
        }
    }

    fn chosen() -> Password {
        Password::new(PASSWORD).unwrap()
    }

    async fn signed_up() -> Fixture {
        let f = fixture();
        f.service.sign_up(&sign_up_request()).await.unwrap();
        f
    }

    #[tokio::test]
    async fn sign_up_creates_an_unverified_publisher_and_records_its_link() {
        let f = fixture();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        let accounts = f.datastore.accounts();
        assert_eq!(accounts.len(), 1);
        let account = &accounts[0];
        assert_eq!(account.email(), &email());
        assert_eq!(account.role(), Role::Publisher);
        assert_eq!(account.status(), AccountStatus::Unverified);
        let profiles = f.datastore.profiles();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].account_id, account.id());
        assert_eq!(profiles[0].display_name, DisplayName::new("Grace").unwrap());
        assert_eq!(
            f.datastore.sent(),
            vec![AccessOutbox::PublisherVerification {
                account_id: account.id()
            }]
        );
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::PublisherSignedUp);
        assert_eq!(audit[0].actor(), &Actor::Account(account.id()));
    }

    /// The token is stored under the id of the message that owes its email, and derived from
    /// that id, so the relay finds it and derives it again when it sends.
    #[tokio::test]
    async fn the_verification_token_is_stored_under_its_message_id_and_derived_from_it() {
        let f = signed_up().await;
        let (id, _) = f.datastore.messages()[0].clone();

        assert_eq!(f.datastore.token_ids(), vec![id.as_uuid()]);
        assert_ok!(
            f.service
                .verify_email(&verification_token_of(&id), &chosen())
                .await
        );
    }

    #[tokio::test]
    async fn sign_up_creates_no_credential() {
        let f = signed_up().await;
        let id = f.datastore.accounts()[0].id();

        assert_eq!(f.datastore.find_password_hash(&id).await.unwrap(), None);
    }

    #[tokio::test]
    async fn verify_email_sets_the_password() {
        let f = signed_up().await;
        let id = f.datastore.accounts()[0].id();

        f.service
            .verify_email(&f.datastore.last_token(), &chosen())
            .await
            .unwrap();

        let hash = f.datastore.find_password_hash(&id).await.unwrap().unwrap();
        assert_eq!(hash.as_ref(), format!("hash:{PASSWORD}"));
    }

    /// The service records the already-registered email for any existing Account, staff
    /// included; the relay sends it to any Account that is not Removed, so the Owner is warned.
    #[tokio::test]
    async fn signing_up_an_owner_email_creates_nothing_and_records_an_already_registered_message() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert!(f.datastore.profiles().is_empty());
        assert_eq!(f.datastore.token_count(), 0);
        assert!(f.datastore.audit().is_empty());
        assert_eq!(
            f.datastore.sent(),
            vec![AccessOutbox::PublisherAlreadyRegistered {
                account_id: f.datastore.accounts()[0].id()
            }]
        );
    }

    #[tokio::test]
    async fn sign_up_never_hashes_a_password() {
        for case in ["new", "unverified", "owner", "removed", "over the limit"] {
            let f = fixture();
            match case {
                "unverified" => {
                    f.datastore
                        .with_account(&Account::unverified_publisher(email()), "x");
                }
                "owner" => f.datastore.with_account(&Account::owner(email()), "x"),
                "removed" => {
                    let mut account = Account::owner(email());
                    account.remove();
                    f.datastore.with_account(&account, "x");
                }
                "over the limit" => {
                    for _ in 0..3 {
                        f.service.resend_verification(&email()).await.unwrap();
                    }
                }
                _ => {}
            }
            let before = f.hasher.hashed.load(Ordering::SeqCst);

            f.service.sign_up(&sign_up_request()).await.unwrap();

            assert_eq!(f.hasher.hashed.load(Ordering::SeqCst), before, "{case}");
        }
    }

    #[tokio::test]
    async fn an_unknown_or_expired_token_costs_no_hash() {
        // The token is a high-entropy secret, so looking it up first reveals nothing; hashing
        // first would give anyone an unauthenticated password hash per request.
        let f = signed_up().await;
        let good = f.datastore.last_token();

        assert_matches!(
            f.service
                .verify_email(&VerificationToken::generate(), &chosen())
                .await,
            Err(VerifyEmailError::UnknownToken)
        );
        f.datastore.expire_tokens();
        assert_matches!(
            f.service.verify_email(&good, &chosen()).await,
            Err(VerifyEmailError::Expired)
        );

        assert_eq!(f.hasher.hashed.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_token_of_an_account_no_longer_unverified_costs_no_hash() {
        let f = signed_up().await;
        let token = f.datastore.last_token();
        // The Account became Active by another path while the token was still stored.
        let mut account = f.datastore.accounts()[0].clone();
        account.verify_email().unwrap();
        f.datastore
            .state
            .lock()
            .unwrap()
            .accounts
            .iter_mut()
            .for_each(|a| *a = account.clone());

        assert_matches!(
            f.service.verify_email(&token, &chosen()).await,
            Err(VerifyEmailError::UnknownToken)
        );
        assert_eq!(f.hasher.hashed.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_usable_token_hashes_the_password_once() {
        let f = signed_up().await;

        f.service
            .verify_email(&f.datastore.last_token(), &chosen())
            .await
            .unwrap();

        assert_eq!(f.hasher.hashed.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_second_use_of_the_token_changes_nothing() {
        let f = signed_up().await;
        let token = f.datastore.last_token();
        f.service.verify_email(&token, &chosen()).await.unwrap();
        let id = f.datastore.accounts()[0].id();
        let other = Password::new("an attacker's password").unwrap();

        assert_matches!(
            f.service.verify_email(&token, &other).await,
            Err(VerifyEmailError::UnknownToken)
        );

        let hash = f.datastore.find_password_hash(&id).await.unwrap().unwrap();
        assert_eq!(hash.as_ref(), format!("hash:{PASSWORD}"));
    }

    #[tokio::test]
    async fn the_limit_covers_sign_ups_against_an_active_address() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        for _ in 0..4 {
            assert_ok!(f.service.sign_up(&sign_up_request()).await);
        }

        let account_id = f.datastore.accounts()[0].id();
        assert_eq!(
            f.datastore.sent(),
            vec![AccessOutbox::PublisherAlreadyRegistered { account_id }; 3]
        );
    }

    #[tokio::test]
    async fn the_limit_covers_removed_addresses() {
        let f = fixture();
        let mut account = Account::owner(email());
        account.remove();
        f.datastore.with_account(&account, "another password!");

        for _ in 0..4 {
            assert_ok!(f.service.sign_up(&sign_up_request()).await);
        }

        assert_eq!(f.datastore.sent().len(), 3);
    }

    #[tokio::test]
    async fn an_unverified_address_over_the_limit_gets_nothing() {
        let f = fixture();
        f.datastore
            .with_account(&Account::unverified_publisher(email()), "x");
        for _ in 0..3 {
            f.service.sign_up(&sign_up_request()).await.unwrap();
        }
        let sent = f.datastore.sent().len();
        let tokens = f.datastore.token_count();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_ok!(f.service.resend_verification(&email()).await);

        assert_eq!(f.datastore.sent().len(), sent);
        assert_eq!(f.datastore.token_count(), tokens);
    }

    #[tokio::test]
    async fn a_new_address_over_the_limit_still_gets_its_account_but_no_email() {
        let f = fixture();
        for _ in 0..3 {
            f.service.resend_verification(&email()).await.unwrap();
        }

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert!(f.datastore.sent().is_empty());
        // Its token is stored under an id of its own, which no message will ever have.
        assert_eq!(f.datastore.token_count(), 1);
    }

    #[tokio::test]
    async fn limits_are_per_address_and_ignore_letter_case() {
        let f = fixture();
        for _ in 0..3 {
            f.service.resend_verification(&email()).await.unwrap();
        }
        let shouting = EmailAddress::new("GRACE@example.com").unwrap();
        let other = EmailAddress::new("alan@example.com").unwrap();
        let now = Utc::now();
        let since = now - TimeDelta::minutes(60);

        let limited = f
            .datastore
            .record_verification_request(&shouting, now, since, 3)
            .await
            .unwrap();
        let allowed = f
            .datastore
            .record_verification_request(&other, now, since, 3)
            .await
            .unwrap();

        assert_eq!(limited, RequestOutcome::Limited);
        assert_eq!(allowed, RequestOutcome::Allowed);
    }

    #[tokio::test]
    async fn a_resend_is_audited_with_the_account_as_actor() {
        let f = signed_up().await;

        f.service.resend_verification(&email()).await.unwrap();

        let audit = f.datastore.audit();
        let last = audit.last().unwrap();
        assert_eq!(last.action(), AuditAction::PublisherVerificationResent);
        assert_eq!(
            last.actor(),
            &Actor::Account(f.datastore.accounts()[0].id())
        );
    }

    #[tokio::test]
    async fn replacing_a_token_does_nothing_unless_the_account_is_unverified() {
        let f = fixture();
        let owner = Account::owner(email());
        f.datastore.with_account(&owner, "another password!");
        let event = AuditEvent::now(
            Actor::Account(owner.id()),
            AuditAction::PublisherVerificationResent,
            crate::domain::audit::Resource::account(&owner.id()),
        );

        f.datastore
            .replace_verification_token(
                &owner.id(),
                &VerificationToken::generate(),
                Utc::now() + TimeDelta::hours(1),
                &event,
                &OutboxMessage::new(AccessOutbox::PublisherVerification {
                    account_id: owner.id(),
                }),
            )
            .await
            .unwrap();

        assert_eq!(f.datastore.token_count(), 0);
        assert!(f.datastore.audit().is_empty());
        assert!(f.datastore.sent().is_empty());
    }

    #[tokio::test]
    async fn sign_up_with_an_unverified_publisher_email_resends_the_link() {
        let f = signed_up().await;
        let first = f.datastore.last_token();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert_eq!(f.datastore.profiles().len(), 1);
        assert_eq!(f.datastore.sent().len(), 2);
        assert_ne!(f.datastore.last_token(), first);
        // The first link stopped working.
        assert_matches!(
            f.service.verify_email(&first, &chosen()).await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    /// An abandoned sign-up (its link expired) blocks nothing: signing up again sends a fresh
    /// link that verifies.
    #[tokio::test]
    async fn sign_up_with_an_abandoned_address_sends_a_fresh_link_that_works() {
        let f = signed_up().await;
        let first = f.datastore.last_token();
        f.datastore.expire_tokens();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        let fresh = f.datastore.last_token();
        assert_ne!(fresh, first);
        assert_ok!(f.service.verify_email(&fresh, &chosen()).await);
        assert_eq!(f.datastore.accounts()[0].status(), AccountStatus::Active);
    }

    #[tokio::test]
    async fn requests_older_than_the_limit_period_are_forgotten() {
        let f = fixture();
        let now = Utc::now();
        for minutes_ago in [61, 120, 59, 0] {
            f.datastore
                .record_verification_request(
                    &email(),
                    now - TimeDelta::minutes(minutes_ago),
                    now - TimeDelta::days(1),
                    100,
                )
                .await
                .unwrap();
        }

        let forgotten = f
            .service
            .forget_old_verification_requests(now)
            .await
            .unwrap();

        // The limit counts the last 60 minutes, so only the two older requests could go.
        assert_eq!(forgotten, 2);
        assert_eq!(f.datastore.request_count(), 2);
    }

    #[tokio::test]
    async fn sign_up_and_resend_share_the_limit() {
        let f = fixture();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_ok!(f.service.resend_verification(&email()).await);
        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_eq!(f.datastore.sent().len(), 3);

        assert_ok!(f.service.resend_verification(&email()).await);
        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.sent().len(), 3);
        assert_eq!(f.datastore.token_count(), 3);
    }

    #[tokio::test]
    async fn a_sign_up_over_the_limit_creates_nothing_and_still_succeeds() {
        let f = signed_up().await;
        f.service.resend_verification(&email()).await.unwrap();
        f.service.resend_verification(&email()).await.unwrap();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert_eq!(f.datastore.sent().len(), 3);
    }

    #[tokio::test]
    async fn resend_sends_a_fresh_link_to_an_unverified_publisher() {
        let f = signed_up().await;
        let first = f.datastore.last_token();

        assert_ok!(f.service.resend_verification(&email()).await);

        assert_eq!(f.datastore.sent().len(), 2);
        assert_ne!(f.datastore.last_token(), first);
        assert_ok!(
            f.service
                .verify_email(&f.datastore.last_token(), &chosen())
                .await
        );
    }

    #[tokio::test]
    async fn resend_does_nothing_for_an_active_account() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        assert_ok!(f.service.resend_verification(&email()).await);

        assert!(f.datastore.sent().is_empty());
        assert_eq!(f.datastore.token_count(), 0);
    }

    #[tokio::test]
    async fn resend_does_nothing_for_an_unknown_address() {
        let f = fixture();

        assert_ok!(f.service.resend_verification(&email()).await);

        assert!(f.datastore.sent().is_empty());
        assert!(f.datastore.accounts().is_empty());
    }

    #[tokio::test]
    async fn verify_email_activates_the_account_once() {
        let f = signed_up().await;
        let token = f.datastore.last_token();

        assert_ok!(f.service.verify_email(&token, &chosen()).await);

        let account = f.datastore.accounts().remove(0);
        assert_eq!(account.status(), AccountStatus::Active);
        assert_eq!(account.role(), Role::Publisher);
        assert!(
            f.datastore
                .find_password_hash(&account.id())
                .await
                .unwrap()
                .is_some()
        );
        let audit = f.datastore.audit();
        assert_eq!(
            audit.last().unwrap().action(),
            AuditAction::PublisherEmailVerified
        );
        assert_eq!(audit.last().unwrap().actor(), &Actor::Account(account.id()));
        assert_matches!(
            f.service.verify_email(&token, &chosen()).await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    #[tokio::test]
    async fn a_token_replaced_after_it_was_looked_up_does_not_verify() {
        let f = signed_up().await;
        let token = f.datastore.last_token();
        f.datastore.resend_before_next_consume();
        let audit = f.datastore.audit().len();

        assert_matches!(
            f.service.verify_email(&token, &chosen()).await,
            Err(VerifyEmailError::UnknownToken)
        );

        let account = f.datastore.accounts().remove(0);
        assert_eq!(account.status(), AccountStatus::Unverified);
        assert_eq!(
            f.datastore.find_password_hash(&account.id()).await.unwrap(),
            None
        );
        assert_eq!(f.datastore.audit().len(), audit);
    }

    #[tokio::test]
    async fn an_unknown_token_is_unknown() {
        let f = signed_up().await;

        assert_matches!(
            f.service
                .verify_email(&VerificationToken::generate(), &chosen())
                .await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    #[tokio::test]
    async fn an_expired_token_is_expired() {
        let f = signed_up().await;
        f.datastore.expire_tokens();

        assert_matches!(
            f.service
                .verify_email(&f.datastore.last_token(), &chosen())
                .await,
            Err(VerifyEmailError::Expired)
        );
        assert_eq!(
            f.datastore.accounts()[0].status(),
            AccountStatus::Unverified
        );
    }

    #[tokio::test]
    async fn an_unverified_publisher_cannot_log_in() {
        let f = signed_up().await;
        let access = AccessService::new(
            f.datastore.clone(),
            f.hasher.clone(),
            FakeTokens,
            NoMessageTokens,
            LoginRateLimit::new(5, 15).unwrap(),
            InviteExpiry::from_hours(72).unwrap(),
            RefreshTokenLifetime::from_days(7).unwrap(),
        );
        let login = LoginRequest::new(email(), Password::new(PASSWORD).unwrap());

        assert_matches!(
            access.login(&login).await,
            Err(LoginError::InvalidCredentials)
        );

        f.service
            .verify_email(&f.datastore.last_token(), &chosen())
            .await
            .unwrap();
        assert_ok!(access.login(&login).await);
    }

    // ---- Profile and review ----

    fn publisher_email(n: usize) -> EmailAddress {
        EmailAddress::new(&format!("publisher{n}@example.com")).unwrap()
    }

    /// An Active Publisher with a Profile filled in for review, in `status`.
    fn publisher_in(f: &Fixture, n: usize, status: ReviewStatus) -> AuthenticatedAccount {
        let account = Account::restore(
            AccountId::new(),
            publisher_email(n),
            Role::Publisher,
            AccountStatus::Active,
        );
        f.datastore.with_account(&account, PASSWORD);
        f.datastore
            .state
            .lock()
            .unwrap()
            .created_at
            .push((account.id(), Utc::now()));
        let mut profile = PublisherProfile::new(account.id(), DisplayName::new("Grace").unwrap());
        profile.legal_name = Some(LegalName::new("Grace Hopper").unwrap());
        profile.description = Some(PublisherDescription::new("Compilers, mostly.").unwrap());
        profile.postal_address = Some(PostalAddress::new("1 Ngong Road, Nairobi").unwrap());
        profile.review_status = status;
        if status == ReviewStatus::Suspended {
            profile.status_before_suspend = Some(ReviewStatus::Verified);
        }
        if matches!(
            status,
            ReviewStatus::AwaitingReview | ReviewStatus::AwaitingReReview
        ) {
            profile.review_requested_at = Some(Utc::now());
        }
        f.datastore.with_profile(&profile);
        AuthenticatedAccount {
            account,
            session_id: SessionId::new(),
            publisher: Some(PublisherStanding {
                review_status: status,
            }),
        }
    }

    fn staff(f: &Fixture) -> AuthenticatedAccount {
        let account = Account::restore(
            AccountId::new(),
            EmailAddress::new("admin@example.com").unwrap(),
            Role::Admin,
            AccountStatus::Active,
        );
        f.datastore.with_account(&account, PASSWORD);
        AuthenticatedAccount {
            account,
            session_id: SessionId::new(),
            publisher: None,
        }
    }

    /// The version of the Publisher's Profile an Admin is shown now: their Viewed Version.
    fn shown(f: &Fixture, id: &AccountId) -> u64 {
        f.datastore.profile(id).version
    }

    fn reason() -> Reason {
        Reason::new("Your website does not load.").unwrap()
    }

    fn page() -> Page {
        Page::new(1, 100).unwrap()
    }

    fn actions(f: &Fixture) -> Vec<AuditAction> {
        f.datastore.audit().iter().map(AuditEvent::action).collect()
    }

    #[tokio::test]
    async fn a_publisher_edits_their_profile_with_an_event_naming_fields_only() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::Verified);
        let changes = ProfileChanges {
            legal_name: Some(LegalName::new("Grace Brewster Hopper").unwrap()),
            website: Change::Set(Website::new("https://grace.example.com").unwrap()),
            ..ProfileChanges::default()
        };

        let profile = f.service.update_profile(&me, changes).await.unwrap();

        assert_eq!(profile, f.datastore.profile(&me.account.id()));
        assert_eq!(profile.version, 1, "every save bumps the version");
        assert_eq!(
            profile.legal_name,
            Some(LegalName::new("Grace Brewster Hopper").unwrap())
        );
        // A legal name change on a Verified Profile starts re-review.
        assert_eq!(profile.review_status, ReviewStatus::AwaitingReReview);
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        let event = &audit[0];
        assert_eq!(event.action(), AuditAction::PublisherProfileUpdated);
        assert_eq!(event.actor(), &Actor::Account(me.account.id()));
        assert_eq!(event.resource().id(), me.account.id().as_uuid().to_string());
        assert_eq!(event.details().len(), 1);
        assert_eq!(
            event.details().get("fields").map(String::as_str),
            Some("legal_name,website")
        );
        // An edit owes the Publisher no email.
        assert!(f.datastore.sent().is_empty());
    }

    #[tokio::test]
    async fn an_edit_that_changes_nothing_stores_nothing() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::Verified);
        let before = f.datastore.profile(&me.account.id());
        let same = ProfileChanges {
            legal_name: before.legal_name.clone(),
            ..ProfileChanges::default()
        };

        let profile = f.service.update_profile(&me, same).await.unwrap();

        assert_eq!(profile, before);
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn an_edit_racing_a_review_is_applied_to_the_new_status() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::AwaitingReview);
        // An Admin verifies the Profile between the edit's read and its save.
        f.datastore.before_next_profile_save(&me.account.id(), |p| {
            p.verify().unwrap();
        });
        let changes = ProfileChanges {
            legal_name: Some(LegalName::new("Grace Brewster Hopper").unwrap()),
            ..ProfileChanges::default()
        };

        let profile = f.service.update_profile(&me, changes).await.unwrap();

        assert_eq!(profile.review_status, ReviewStatus::AwaitingReReview);
        assert_eq!(f.datastore.profile(&me.account.id()), profile);
    }

    #[tokio::test]
    async fn a_publisher_reads_their_own_profile() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);

        let profile = f.service.get_profile(&me).await.unwrap();

        assert_eq!(profile, f.datastore.profile(&me.account.id()));
    }

    #[tokio::test]
    async fn staff_have_no_publisher_profile() {
        let f = fixture();
        let admin = staff(&f);

        assert_matches!(
            f.service.get_profile(&admin).await,
            Err(ProfileError::Forbidden)
        );
        assert_matches!(
            f.service
                .update_profile(&admin, ProfileChanges::default())
                .await,
            Err(ProfileError::Forbidden)
        );
        assert_matches!(
            f.service.request_review(&admin).await,
            Err(RequestReviewError::Forbidden)
        );
    }

    #[tokio::test]
    async fn request_review_moves_to_awaiting_review() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);

        let profile = f.service.request_review(&me).await.unwrap();

        assert_eq!(profile.review_status, ReviewStatus::AwaitingReview);
        assert!(profile.review_requested_at.is_some());
        assert_eq!(f.datastore.profile(&me.account.id()), profile);
        let audit = f.datastore.audit();
        assert_eq!(actions(&f), vec![AuditAction::PublisherReviewRequested]);
        assert_eq!(audit[0].actor(), &Actor::Account(me.account.id()));
        // Submitting for review sends nothing.
        assert!(f.datastore.sent().is_empty());
    }

    #[tokio::test]
    async fn request_review_lists_missing_fields() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);
        let mut profile = f.datastore.profile(&me.account.id());
        profile.legal_name = None;
        profile.description = None;
        profile.postal_address = None;
        f.datastore.with_profile(&profile);

        let result = f.service.request_review(&me).await;

        assert_matches!(
            result,
            Err(RequestReviewError::Missing(fields))
                if fields == vec!["legal_name", "description", "postal_address"]
        );
        assert_eq!(f.datastore.profile(&me.account.id()), profile);
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn request_review_from_any_other_status_is_wrong_status() {
        let f = fixture();
        for (n, status) in [
            ReviewStatus::AwaitingReview,
            ReviewStatus::Verified,
            ReviewStatus::AwaitingReReview,
            ReviewStatus::Suspended,
        ]
        .into_iter()
        .enumerate()
        {
            let me = publisher_in(&f, n, status);
            assert_matches!(
                f.service.request_review(&me).await,
                Err(RequestReviewError::WrongStatus),
                "{status:?}"
            );
        }
        // And a request racing a review action that changed the status.
        let me = publisher_in(&f, 9, ReviewStatus::Rejected);
        f.datastore.before_next_profile_save(&me.account.id(), |p| {
            p.suspend().unwrap();
        });
        assert_matches!(
            f.service.request_review(&me).await,
            Err(RequestReviewError::WrongStatus)
        );
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn the_queue_puts_re_reviews_first_then_oldest() {
        let f = fixture();
        let at = |minutes| Utc::now() - TimeDelta::minutes(minutes);
        let mut ids = Vec::new();
        for (n, status, requested) in [
            (1, ReviewStatus::AwaitingReview, at(30)),
            (2, ReviewStatus::AwaitingReReview, at(10)),
            (3, ReviewStatus::AwaitingReview, at(60)),
            (4, ReviewStatus::AwaitingReReview, at(20)),
            (5, ReviewStatus::Verified, at(90)),
            (6, ReviewStatus::NotSubmitted, at(90)),
        ] {
            let publisher = publisher_in(&f, n, status);
            let mut profile = f.datastore.profile(&publisher.account.id());
            profile.review_requested_at = Some(requested);
            f.datastore.with_profile(&profile);
            ids.push(publisher.account.id());
        }
        let admin = staff(&f);

        let queue = f.service.review_queue(&admin, None, page()).await.unwrap();
        let second_page = f
            .service
            .review_queue(&admin, None, Page::new(2, 3).unwrap())
            .await
            .unwrap();

        let order: Vec<_> = queue.iter().map(|p| p.account_id).collect();
        assert_eq!(order, vec![ids[3], ids[1], ids[2], ids[0]]);
        let rest: Vec<_> = second_page.iter().map(|p| p.account_id).collect();
        assert_eq!(rest, vec![ids[0]]);
    }

    #[tokio::test]
    async fn the_queue_can_be_filtered_to_one_status() {
        let f = fixture();
        let at = |minutes| Utc::now() - TimeDelta::minutes(minutes);
        let mut ids = Vec::new();
        for (n, status, requested) in [
            (1, ReviewStatus::Verified, at(30)),
            (2, ReviewStatus::AwaitingReReview, at(10)),
            (3, ReviewStatus::Verified, at(60)),
            (4, ReviewStatus::Suspended, at(20)),
        ] {
            let publisher = publisher_in(&f, n, status);
            let mut profile = f.datastore.profile(&publisher.account.id());
            profile.review_requested_at = Some(requested);
            f.datastore.with_profile(&profile);
            ids.push(publisher.account.id());
        }
        let admin = staff(&f);

        let verified = f
            .service
            .review_queue(&admin, Some(ReviewStatus::Verified), page())
            .await
            .unwrap();
        let none = f
            .service
            .review_queue(&admin, Some(ReviewStatus::Rejected), page())
            .await
            .unwrap();

        let order: Vec<_> = verified.iter().map(|p| p.account_id).collect();
        assert_eq!(order, vec![ids[2], ids[0]]);
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn an_admin_sees_a_publisher_with_their_newsletters() {
        let f = fixture();
        let publisher = publisher_in(&f, 1, ReviewStatus::Verified);
        let id = publisher.account.id();
        let draft = f.datastore.with_newsletter(&id, NewsletterStatus::Draft);
        let live = f
            .datastore
            .with_newsletter(&id, NewsletterStatus::Published);
        f.datastore
            .with_newsletter(&AccountId::new(), NewsletterStatus::Published);
        let admin = staff(&f);

        let detail = f.service.get_publisher(&admin, &id).await.unwrap();

        assert_eq!(detail.profile, f.datastore.profile(&id));
        assert_eq!(detail.email, publisher_email(1));
        let newsletters: Vec<_> = detail.newsletters.iter().map(|n| n.id).collect();
        assert_eq!(newsletters, vec![draft, live]);
        assert_matches!(
            f.service.get_publisher(&admin, &AccountId::new()).await,
            Err(GetPublisherError::NotFound)
        );
    }

    #[tokio::test]
    async fn verify_and_reject_notify_the_publisher() {
        let f = fixture();
        let admin = staff(&f);
        let first = publisher_in(&f, 1, ReviewStatus::AwaitingReview);
        let second = publisher_in(&f, 2, ReviewStatus::AwaitingReReview);

        let verified = f
            .service
            .verify(&admin, &first.account.id(), shown(&f, &first.account.id()))
            .await
            .unwrap();
        let rejected = f
            .service
            .reject(
                &admin,
                &second.account.id(),
                &reason(),
                shown(&f, &second.account.id()),
            )
            .await
            .unwrap();

        assert_eq!(verified.review_status, ReviewStatus::Verified);
        assert_eq!(rejected.review_status, ReviewStatus::Rejected);
        assert_eq!(f.datastore.profile(&first.account.id()), verified);
        assert_eq!(f.datastore.profile(&second.account.id()), rejected);
        assert_eq!(
            f.datastore.sent(),
            vec![
                AccessOutbox::PublisherVerified {
                    account_id: first.account.id()
                },
                AccessOutbox::PublisherRejected {
                    account_id: second.account.id(),
                    reason: reason()
                },
            ]
        );
        let audit = f.datastore.audit();
        assert_eq!(
            actions(&f),
            vec![
                AuditAction::PublisherVerified,
                AuditAction::PublisherRejected
            ]
        );
        assert!(
            audit
                .iter()
                .all(|e| e.actor() == &Actor::Account(admin.account.id()))
        );
        assert_eq!(
            audit[1].details().get("reason").map(String::as_str),
            Some(reason().as_ref())
        );
    }

    #[tokio::test]
    async fn a_rejected_publisher_resubmits() {
        let f = fixture();
        let admin = staff(&f);
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);
        let id = me.account.id();

        f.service.request_review(&me).await.unwrap();
        f.service
            .reject(&admin, &id, &reason(), shown(&f, &id))
            .await
            .unwrap();
        let changes = ProfileChanges {
            website: Change::Set(Website::new("https://grace.example.com").unwrap()),
            ..ProfileChanges::default()
        };
        let edited = f.service.update_profile(&me, changes).await.unwrap();
        let resubmitted = f.service.request_review(&me).await.unwrap();
        let verified = f.service.verify(&admin, &id, shown(&f, &id)).await.unwrap();

        assert_eq!(edited.review_status, ReviewStatus::Rejected);
        assert_eq!(resubmitted.review_status, ReviewStatus::AwaitingReview);
        assert_eq!(verified.review_status, ReviewStatus::Verified);
        assert_eq!(
            actions(&f),
            vec![
                AuditAction::PublisherReviewRequested,
                AuditAction::PublisherRejected,
                AuditAction::PublisherProfileUpdated,
                AuditAction::PublisherReviewRequested,
                AuditAction::PublisherVerified,
            ]
        );
    }

    #[tokio::test]
    async fn suspend_unpublishes_their_published_newsletters_and_notifies() {
        let f = fixture();
        let admin = staff(&f);
        let publisher = publisher_in(&f, 1, ReviewStatus::Verified);
        let id = publisher.account.id();
        let live = f
            .datastore
            .with_newsletter(&id, NewsletterStatus::Published);
        let draft = f.datastore.with_newsletter(&id, NewsletterStatus::Draft);
        let someone_elses = f
            .datastore
            .with_newsletter(&AccountId::new(), NewsletterStatus::Published);

        let profile = f.service.suspend(&admin, &id, &reason()).await.unwrap();

        assert_eq!(profile.review_status, ReviewStatus::Suspended);
        assert_eq!(profile.status_before_suspend, Some(ReviewStatus::Verified));
        assert_eq!(f.datastore.profile(&id), profile);
        assert_eq!(
            f.datastore.newsletter_status(live),
            NewsletterStatus::Unpublished
        );
        assert_eq!(
            f.datastore.newsletter_status(draft),
            NewsletterStatus::Draft
        );
        assert_eq!(
            f.datastore.newsletter_status(someone_elses),
            NewsletterStatus::Published
        );
        assert_eq!(
            f.datastore.sent(),
            vec![AccessOutbox::PublisherSuspended {
                account_id: id,
                reason: reason()
            }]
        );
        let audit = f.datastore.audit();
        assert_eq!(
            actions(&f),
            vec![
                AuditAction::PublisherSuspended,
                AuditAction::NewsletterUnpublished
            ]
        );
        assert_eq!(
            audit[0].details().get("reason").map(String::as_str),
            Some(reason().as_ref())
        );
        assert_eq!(audit[1].resource().id(), live.as_uuid().to_string());
        assert_eq!(audit[1].actor(), &Actor::Account(admin.account.id()));
        assert_eq!(
            audit[1].details().get("reason").map(String::as_str),
            Some("suspended")
        );
    }

    #[tokio::test]
    async fn reinstate_leaves_newsletters_unpublished() {
        let f = fixture();
        let admin = staff(&f);
        let publisher = publisher_in(&f, 1, ReviewStatus::Verified);
        let id = publisher.account.id();
        let live = f
            .datastore
            .with_newsletter(&id, NewsletterStatus::Published);
        f.service.suspend(&admin, &id, &reason()).await.unwrap();

        let profile = f.service.reinstate(&admin, &id).await.unwrap();

        assert_eq!(profile.review_status, ReviewStatus::Verified);
        assert_eq!(profile.status_before_suspend, None);
        assert_eq!(f.datastore.profile(&id), profile);
        assert_eq!(
            f.datastore.newsletter_status(live),
            NewsletterStatus::Unpublished
        );
        assert_eq!(
            f.datastore.sent(),
            vec![
                AccessOutbox::PublisherSuspended {
                    account_id: id,
                    reason: reason()
                },
                AccessOutbox::PublisherReinstated { account_id: id },
            ]
        );
        assert_eq!(actions(&f).last(), Some(&AuditAction::PublisherReinstated));
    }

    #[tokio::test]
    async fn review_actions_from_the_wrong_status_are_wrong_status() {
        use ReviewStatus::*;
        let f = fixture();
        let admin = staff(&f);
        let all = [
            NotSubmitted,
            AwaitingReview,
            Verified,
            Rejected,
            AwaitingReReview,
            Suspended,
        ];
        let mut n = 0;
        for status in all {
            let mut fresh = || {
                n += 1;
                publisher_in(&f, n, status).account.id()
            };
            let decide_ok = matches!(status, AwaitingReview | AwaitingReReview);
            let suspend_ok = matches!(status, Verified | AwaitingReReview | Rejected);
            let reinstate_ok = status == Suspended;
            let id = fresh();
            let verify = f.service.verify(&admin, &id, shown(&f, &id)).await;
            let id = fresh();
            let reject = f
                .service
                .reject(&admin, &id, &reason(), shown(&f, &id))
                .await;
            let suspend = f.service.suspend(&admin, &fresh(), &reason()).await;
            let reinstate = f.service.reinstate(&admin, &fresh()).await;
            for (name, result, ok) in [
                ("verify", verify, decide_ok),
                ("reject", reject, decide_ok),
                ("suspend", suspend, suspend_ok),
                ("reinstate", reinstate, reinstate_ok),
            ] {
                if ok {
                    assert_ok!(result, "{name} from {status:?}");
                } else {
                    assert_matches!(
                        result,
                        Err(ReviewError::WrongStatus),
                        "{name} from {status:?}"
                    );
                }
            }
        }
        let attempted = f.datastore.sent().len();

        // A review action racing another change to the status is refused, not retried: a
        // verify or reject because the Profile is no longer the one viewed.
        let id = publisher_in(&f, 99, AwaitingReview).account.id();
        f.datastore.before_next_profile_save(&id, |p| {
            p.reject().unwrap();
        });
        assert_matches!(
            f.service.verify(&admin, &id, shown(&f, &id)).await,
            Err(ReviewError::Changed)
        );
        let id = publisher_in(&f, 98, Verified).account.id();
        f.datastore.before_next_profile_save(&id, |p| {
            p.review_status = AwaitingReReview;
        });
        assert_matches!(
            f.service.suspend(&admin, &id, &reason()).await,
            Err(ReviewError::WrongStatus)
        );
        assert_eq!(f.datastore.sent().len(), attempted);
    }

    #[tokio::test]
    async fn review_actions_on_an_account_that_is_not_a_publisher_are_not_found() {
        let f = fixture();
        let admin = staff(&f);
        let removed = publisher_in(&f, 1, ReviewStatus::Verified);
        let mut account = removed.account.clone();
        account.remove();
        f.datastore
            .state
            .lock()
            .unwrap()
            .accounts
            .iter_mut()
            .filter(|a| a.id() == account.id())
            .for_each(|a| *a = account.clone());

        for id in [admin.account.id(), AccountId::new(), account.id()] {
            assert_matches!(
                f.service.suspend(&admin, &id, &reason()).await,
                Err(ReviewError::NotFound)
            );
            assert_matches!(
                f.service.verify(&admin, &id, 0).await,
                Err(ReviewError::NotFound)
            );
            assert_matches!(
                f.service.reject(&admin, &id, &reason(), 0).await,
                Err(ReviewError::NotFound)
            );
            assert_matches!(
                f.service.reinstate(&admin, &id).await,
                Err(ReviewError::NotFound)
            );
            assert_matches!(
                f.service.get_publisher(&admin, &id).await,
                Err(GetPublisherError::NotFound)
            );
        }
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn a_publisher_cannot_reach_admin_review_operations() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::Verified);
        let other = publisher_in(&f, 2, ReviewStatus::AwaitingReview);
        let id = other.account.id();
        let before = f.datastore.profiles();

        assert_matches!(
            f.service.review_queue(&me, None, page()).await,
            Err(ReviewQueueError::Forbidden)
        );
        assert_matches!(
            f.service.get_publisher(&me, &id).await,
            Err(GetPublisherError::Forbidden)
        );
        assert_matches!(
            f.service.verify(&me, &id, 0).await,
            Err(ReviewError::Forbidden)
        );
        assert_matches!(
            f.service.reject(&me, &id, &reason(), 0).await,
            Err(ReviewError::Forbidden)
        );
        assert_matches!(
            f.service.suspend(&me, &me.account.id(), &reason()).await,
            Err(ReviewError::Forbidden)
        );
        assert_matches!(
            f.service.reinstate(&me, &me.account.id()).await,
            Err(ReviewError::Forbidden)
        );
        assert_eq!(f.datastore.profiles(), before);
        assert!(f.datastore.audit().is_empty());
        assert!(f.datastore.sent().is_empty());
    }

    fn new_legal_name() -> LegalName {
        LegalName::new("Grace Brewster Hopper").unwrap()
    }

    /// A Publisher's own edit, as another request stores it.
    fn edit_legal_name(profile: &mut PublisherProfile) {
        let changes = ProfileChanges {
            legal_name: Some(new_legal_name()),
            ..ProfileChanges::default()
        };
        profile.update(changes, Utc::now());
    }

    #[tokio::test]
    async fn concurrent_edits_both_survive() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);
        let id = me.account.id();
        // Another edit of the website lands between this edit's read and its save.
        f.datastore.before_next_profile_save(&id, |p| {
            p.website = Some(Website::new("https://grace.example.com").unwrap());
        });
        let changes = ProfileChanges {
            legal_name: Some(new_legal_name()),
            ..ProfileChanges::default()
        };

        let profile = f.service.update_profile(&me, changes).await.unwrap();

        assert_eq!(profile.legal_name, Some(new_legal_name()));
        assert_eq!(
            profile.website,
            Some(Website::new("https://grace.example.com").unwrap())
        );
        assert_eq!(profile.version, 2);
        assert_eq!(f.datastore.profile(&id), profile);
    }

    #[tokio::test]
    async fn an_edit_that_loses_every_race_is_a_conflict() {
        let f = fixture();
        let me = publisher_in(&f, 1, ReviewStatus::NotSubmitted);
        let id = me.account.id();
        for _ in 0..2 {
            f.datastore.before_next_profile_save(&id, |p| {
                p.website = Some(Website::new("https://grace.example.com").unwrap());
            });
        }
        let changes = ProfileChanges {
            legal_name: Some(new_legal_name()),
            ..ProfileChanges::default()
        };

        let result = f.service.update_profile(&me, changes).await;

        assert_matches!(result, Err(ProfileError::Conflict));
        assert_ne!(f.datastore.profile(&id).legal_name, Some(new_legal_name()));
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn an_edit_racing_a_reinstate_survives_and_the_reinstate_is_wrong_status() {
        let f = fixture();
        let admin = staff(&f);
        let id = publisher_in(&f, 1, ReviewStatus::Suspended).account.id();
        // The suspended Publisher changes their legal name while the Admin reinstates them.
        f.datastore.before_next_profile_save(&id, edit_legal_name);

        let result = f.service.reinstate(&admin, &id).await;

        assert_matches!(result, Err(ReviewError::WrongStatus));
        let stored = f.datastore.profile(&id);
        assert_eq!(stored.legal_name, Some(new_legal_name()));
        assert_eq!(stored.review_status, ReviewStatus::Suspended);
        assert!(stored.re_review_pending);
        assert!(f.datastore.sent().is_empty());
        // Reinstating again now sees the change and awaits re-review.
        let reinstated = f.service.reinstate(&admin, &id).await.unwrap();
        assert_eq!(reinstated.review_status, ReviewStatus::AwaitingReReview);
        assert_eq!(reinstated.legal_name, Some(new_legal_name()));
    }

    #[tokio::test]
    async fn verify_racing_a_legal_name_edit_is_changed() {
        let f = fixture();
        let admin = staff(&f);
        let id = publisher_in(&f, 1, ReviewStatus::AwaitingReReview)
            .account
            .id();
        // The Publisher changes their legal name again while the Admin approves the one they saw.
        f.datastore.before_next_profile_save(&id, edit_legal_name);

        let result = f.service.verify(&admin, &id, shown(&f, &id)).await;

        assert_matches!(result, Err(ReviewError::Changed));
        let stored = f.datastore.profile(&id);
        assert_eq!(stored.review_status, ReviewStatus::AwaitingReReview);
        assert_eq!(stored.legal_name, Some(new_legal_name()));
        assert!(f.datastore.sent().is_empty());
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn an_edit_between_view_and_verify_is_changed_and_stays_unverified() {
        let f = fixture();
        let admin = staff(&f);
        let me = publisher_in(&f, 1, ReviewStatus::AwaitingReview);
        let id = me.account.id();
        let viewed = f
            .service
            .get_publisher(&admin, &id)
            .await
            .unwrap()
            .profile
            .version;
        // The Publisher changes their legal name after the Admin opened their Profile.
        let changes = ProfileChanges {
            legal_name: Some(new_legal_name()),
            ..ProfileChanges::default()
        };
        f.service.update_profile(&me, changes).await.unwrap();
        let before = f.datastore.audit().len();

        let verify = f.service.verify(&admin, &id, viewed).await;
        let reject = f.service.reject(&admin, &id, &reason(), viewed).await;

        assert_matches!(verify, Err(ReviewError::Changed));
        assert_matches!(reject, Err(ReviewError::Changed));
        let stored = f.datastore.profile(&id);
        assert_eq!(stored.review_status, ReviewStatus::AwaitingReview);
        assert_eq!(stored.legal_name, Some(new_legal_name()));
        assert_eq!(f.datastore.audit().len(), before);
        assert!(f.datastore.sent().is_empty());
        // Verifying the version now shown succeeds.
        let shown = f.datastore.profile(&id).version;
        let verified = f.service.verify(&admin, &id, shown).await.unwrap();
        assert_eq!(verified.review_status, ReviewStatus::Verified);
    }

    #[tokio::test]
    async fn reinstate_with_a_pending_re_review_awaits_re_review() {
        let f = fixture();
        let admin = staff(&f);
        let me = publisher_in(&f, 1, ReviewStatus::Verified);
        let id = me.account.id();
        f.service.suspend(&admin, &id, &reason()).await.unwrap();
        let changes = ProfileChanges {
            legal_name: Some(new_legal_name()),
            ..ProfileChanges::default()
        };
        let edited = f.service.update_profile(&me, changes).await.unwrap();
        assert!(edited.re_review_pending);
        let before = Utc::now();

        let profile = f.service.reinstate(&admin, &id).await.unwrap();

        assert_eq!(profile.review_status, ReviewStatus::AwaitingReReview);
        assert!(!profile.re_review_pending);
        assert_eq!(profile.status_before_suspend, None);
        assert!(profile.review_requested_at.is_some_and(|at| at >= before));
        assert_eq!(f.datastore.profile(&id), profile);
        let queue = f.service.review_queue(&admin, None, page()).await.unwrap();
        assert_eq!(queue, vec![profile]);
    }
}
