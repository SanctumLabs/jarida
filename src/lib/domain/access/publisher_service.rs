/*!
Module `publisher_service` provides the canonical implementation of the [PublisherServicePort]:
how someone signs up as a Publisher and proves they own their Email Address.
*/

use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::ports::access_datastore::{
    AccessDatastorePort, ConsumeVerificationError, InsertPublisherError, RequestOutcome,
};
use crate::domain::access::ports::dto::publisher::{
    ResendVerificationError, SignUp, SignUpError, VerifyEmailError,
};
use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::access::values::{
    AccountStatus, Role, VerificationExpiry, VerificationRequestLimit, VerificationToken,
};
use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::shared::values::email::EmailAddress;
use chrono::Utc;

/// Canonical implementation of the [PublisherServicePort], through which Publisher sign-up is
/// consumed.
#[derive(Debug, Clone)]
pub struct PublisherService<D, H, N>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    N: PublisherNotifierPort,
{
    datastore: D,
    hasher: H,
    notifier: N,
    request_limit: VerificationRequestLimit,
    verification_expiry: VerificationExpiry,
}

impl<D, H, N> PublisherService<D, H, N>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    N: PublisherNotifierPort,
{
    pub fn new(
        datastore: D,
        hasher: H,
        notifier: N,
        request_limit: VerificationRequestLimit,
        verification_expiry: VerificationExpiry,
    ) -> Self {
        Self {
            datastore,
            hasher,
            notifier,
            request_limit,
            verification_expiry,
        }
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

    /// Replace the Unverified Publisher's Verification Token with a new one, then send it. The
    /// token is stored before the email is sent, so a failed send leaves a token that a resend
    /// replaces. A failed send is logged, not returned: the caller must not learn whether the
    /// address has an Account.
    async fn renew_and_send(&self, account: &Account) -> Result<(), anyhow::Error> {
        let token = VerificationToken::generate();
        let expires_at = self.verification_expiry.expires_at(&Utc::now());
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::PublisherVerificationResent,
            Resource::account(&account.id()),
        );
        self.datastore
            .replace_verification_token(&account.id(), &token, expires_at, &event)
            .await?;
        self.send_verification(account.email(), &token).await;
        Ok(())
    }

    async fn send_verification(&self, email: &EmailAddress, token: &VerificationToken) {
        // The notifier returns without awaiting delivery, so this costs the same as no send.
        if let Err(e) = self.notifier.send_verification(email, token).await {
            tracing::error!(error = ?e, "failed to send a verification email");
        }
    }
}

impl<D, H, N> PublisherServicePort for PublisherService<D, H, N>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    N: PublisherNotifierPort,
{
    #[tracing::instrument(name = "Sign up publisher", skip_all)]
    async fn sign_up(&self, req: &SignUp) -> Result<(), SignUpError> {
        // Hash whichever the outcome, so the time taken does not reveal whether the address has
        // an Account.
        let hash = self.hasher.hash(&req.password).await?;
        let limited = self.record_request(&req.email).await? == RequestOutcome::Limited;

        let Some(existing) = self.datastore.find_account_by_email(&req.email).await? else {
            // The limit applies only to sending: a new address always gets its Account, even
            // when it asked for too many links already.
            let account = Account::unverified_publisher(req.email.clone());
            let profile = PublisherProfile::new(account.id(), req.display_name.clone());
            let token = VerificationToken::generate();
            let event = AuditEvent::now(
                Actor::Account(account.id()),
                AuditAction::PublisherSignedUp,
                Resource::account(&account.id()),
            );
            let expires_at = self.verification_expiry.expires_at(&Utc::now());
            match self
                .datastore
                .insert_publisher(&account, &hash, &profile, &token, expires_at, &event)
                .await
            {
                Ok(()) => {
                    if !limited {
                        self.send_verification(account.email(), &token).await;
                    }
                }
                // A concurrent sign-up of the same address stored its Account first, and sent
                // its own link.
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
            self.renew_and_send(&existing).await?;
        } else if let Err(e) = self
            // The notifier returns without awaiting delivery, so this costs the same as no send.
            .notifier
            .send_already_registered(&req.email)
            .await
        {
            tracing::error!(error = ?e, "failed to send an already registered email");
        }
        Ok(())
    }

    #[tracing::instrument(name = "Verify publisher email", skip_all)]
    async fn verify_email(&self, token: &VerificationToken) -> Result<(), VerifyEmailError> {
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
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::PublisherEmailVerified,
            Resource::account(&account.id()),
        );
        match self.datastore.consume_verification(&account, &event).await {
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
            self.renew_and_send(&account).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::PublisherService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::{LoginAttemptId, SessionId};
    use crate::domain::access::entities::publisher_profile::PublisherProfile;
    use crate::domain::access::ports::access_datastore::{
        AcceptInviteStoreError, AccessDatastorePort, ConsumeVerificationError, InsertOwnerError,
        InsertPublisherError, RemoveAccountStoreError, RequestOutcome, RotateOutcome,
        SaveInviteError, StartSessionError, StoredRefreshToken, StoredVerification,
    };
    use crate::domain::access::ports::access_tokens::{
        AccessClaims, AccessTokensPort, InvalidAccessToken,
    };
    use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
    use crate::domain::access::ports::dto::login_request::{LoginError, LoginRequest};
    use crate::domain::access::ports::dto::publisher::{SignUp, VerifyEmailError};
    use crate::domain::access::ports::invite_sender::InviteSenderPort;
    use crate::domain::access::ports::password_hasher::PasswordHasherPort;
    use crate::domain::access::ports::publisher_notifier::PublisherNotifierPort;
    use crate::domain::access::ports::publisher_service::PublisherServicePort;
    use crate::domain::access::service::AccessService;
    use crate::domain::access::values::{
        AccessToken, AccountStatus, DisplayName, InviteExpiry, InviteToken, IssuedAccessToken,
        LoginRateLimit, Password, PasswordHash, Reason, RefreshToken, RefreshTokenLifetime, Role,
        VerificationExpiry, VerificationRequestLimit, VerificationToken,
    };
    use crate::domain::audit::{Actor, AuditAction, AuditEvent};
    use crate::domain::shared::ids::AccountId;
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_err, assert_matches, assert_ok};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct StoredVerificationToken {
        account_id: AccountId,
        token: VerificationToken,
        expires_at: DateTime<Utc>,
        used: bool,
        replaced: bool,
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

        async fn list_accounts(&self) -> Result<Vec<Account>, anyhow::Error> {
            Ok(self.accounts())
        }

        async fn insert_owner(
            &self,
            _account: &Account,
            _hash: &PasswordHash,
            _event: &AuditEvent,
        ) -> Result<(), InsertOwnerError> {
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
            hash: &PasswordHash,
            profile: &PublisherProfile,
            token: &VerificationToken,
            expires_at: DateTime<Utc>,
            event: &AuditEvent,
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
            state.hashes.push((account.id(), hash.clone()));
            state.profiles.push(profile.clone());
            state.tokens.push(StoredVerificationToken {
                account_id: account.id(),
                token: token.clone(),
                expires_at,
                used: false,
                replaced: false,
            });
            state.audit.push(event.clone());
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
            account: &Account,
            event: &AuditEvent,
        ) -> Result<(), ConsumeVerificationError> {
            let mut state = self.state.lock().unwrap();
            let stored = state
                .accounts
                .iter_mut()
                .find(|a| a.id() == account.id())
                .filter(|a| a.status() == AccountStatus::Unverified)
                .ok_or(ConsumeVerificationError::AlreadyUsed)?;
            *stored = account.clone();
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
                .filter(|(e, at)| same_email(e, email) && *at > period_start)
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
                account_id: *id,
                token: token.clone(),
                expires_at,
                used: false,
                replaced: false,
            });
            Ok(())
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
    struct NoInvites;

    impl InviteSenderPort for NoInvites {
        async fn send_invite(
            &self,
            _email: &EmailAddress,
            _token: &InviteToken,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Sent {
        Verification(EmailAddress, VerificationToken),
        AlreadyRegistered(EmailAddress),
    }

    #[derive(Debug, Clone, Default)]
    struct RecordingNotifier {
        sent: Arc<Mutex<Vec<Sent>>>,
        failing: Arc<Mutex<bool>>,
    }

    impl RecordingNotifier {
        fn sent(&self) -> Vec<Sent> {
            self.sent.lock().unwrap().clone()
        }

        fn last_token(&self) -> VerificationToken {
            self.sent()
                .into_iter()
                .rev()
                .find_map(|s| match s {
                    Sent::Verification(_, token) => Some(token),
                    Sent::AlreadyRegistered(_) => None,
                })
                .expect("a verification email was sent")
        }

        fn set_failing(&self, failing: bool) {
            *self.failing.lock().unwrap() = failing;
        }

        fn record(&self, sent: Sent) -> Result<(), anyhow::Error> {
            if *self.failing.lock().unwrap() {
                return Err(anyhow::anyhow!("the mail server is down"));
            }
            self.sent.lock().unwrap().push(sent);
            Ok(())
        }
    }

    impl PublisherNotifierPort for RecordingNotifier {
        async fn send_verification(
            &self,
            email: &EmailAddress,
            token: &VerificationToken,
        ) -> Result<(), anyhow::Error> {
            self.record(Sent::Verification(email.clone(), token.clone()))
        }

        async fn send_already_registered(&self, email: &EmailAddress) -> Result<(), anyhow::Error> {
            self.record(Sent::AlreadyRegistered(email.clone()))
        }

        async fn send_verified(&self, _email: &EmailAddress) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn send_rejected(
            &self,
            _email: &EmailAddress,
            _reason: &Reason,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn send_suspended(
            &self,
            _email: &EmailAddress,
            _reason: &Reason,
        ) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }

        async fn send_reinstated(&self, _email: &EmailAddress) -> Result<(), anyhow::Error> {
            unreachable!("not used by publisher sign-up")
        }
    }

    const PASSWORD: &str = "correct horse battery";

    struct Fixture {
        service: PublisherService<InMemoryAccessDatastore, PlainHasher, RecordingNotifier>,
        datastore: InMemoryAccessDatastore,
        hasher: PlainHasher,
        notifier: RecordingNotifier,
    }

    fn fixture() -> Fixture {
        let datastore = InMemoryAccessDatastore::default();
        let hasher = PlainHasher::default();
        let notifier = RecordingNotifier::default();
        let service = PublisherService::new(
            datastore.clone(),
            hasher.clone(),
            notifier.clone(),
            VerificationRequestLimit::new(3, 60).unwrap(),
            VerificationExpiry::from_hours(24).unwrap(),
        );
        Fixture {
            service,
            datastore,
            hasher,
            notifier,
        }
    }

    fn email() -> EmailAddress {
        EmailAddress::new("grace@example.com").unwrap()
    }

    fn sign_up_request() -> SignUp {
        SignUp {
            email: email(),
            password: Password::new(PASSWORD).unwrap(),
            display_name: DisplayName::new("Grace").unwrap(),
        }
    }

    async fn signed_up() -> Fixture {
        let f = fixture();
        f.service.sign_up(&sign_up_request()).await.unwrap();
        f
    }

    #[tokio::test]
    async fn sign_up_creates_an_unverified_publisher_and_sends_a_link() {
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
            f.notifier.sent(),
            vec![Sent::Verification(email(), f.notifier.last_token())]
        );
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::PublisherSignedUp);
        assert_eq!(audit[0].actor(), &Actor::Account(account.id()));
    }

    #[tokio::test]
    async fn sign_up_stores_the_hash_of_the_password() {
        let f = signed_up().await;
        let id = f.datastore.accounts()[0].id();

        let hash = f.datastore.find_password_hash(&id).await.unwrap().unwrap();

        assert_eq!(hash.as_ref(), format!("hash:{PASSWORD}"));
    }

    #[tokio::test]
    async fn sign_up_with_an_existing_admin_email_creates_nothing_and_warns_that_address() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert!(f.datastore.profiles().is_empty());
        assert_eq!(f.datastore.token_count(), 0);
        assert!(f.datastore.audit().is_empty());
        assert_eq!(f.notifier.sent(), vec![Sent::AlreadyRegistered(email())]);
    }

    #[tokio::test]
    async fn sign_up_hashes_the_password_whichever_the_outcome() {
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

            assert_eq!(f.hasher.hashed.load(Ordering::SeqCst), before + 1, "{case}");
        }
    }

    #[tokio::test]
    async fn the_limit_covers_sign_ups_against_an_active_address() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        for _ in 0..4 {
            assert_ok!(f.service.sign_up(&sign_up_request()).await);
        }

        assert_eq!(f.notifier.sent(), vec![Sent::AlreadyRegistered(email()); 3]);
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

        assert_eq!(f.notifier.sent().len(), 3);
    }

    #[tokio::test]
    async fn an_unverified_address_over_the_limit_gets_nothing() {
        let f = fixture();
        f.datastore
            .with_account(&Account::unverified_publisher(email()), "x");
        for _ in 0..3 {
            f.service.sign_up(&sign_up_request()).await.unwrap();
        }
        let sent = f.notifier.sent().len();
        let tokens = f.datastore.token_count();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_ok!(f.service.resend_verification(&email()).await);

        assert_eq!(f.notifier.sent().len(), sent);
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
        assert!(f.notifier.sent().is_empty());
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
            )
            .await
            .unwrap();

        assert_eq!(f.datastore.token_count(), 0);
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn sign_up_with_an_unverified_publisher_email_resends_the_link() {
        let f = signed_up().await;
        let first = f.notifier.last_token();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert_eq!(f.datastore.profiles().len(), 1);
        assert_eq!(f.notifier.sent().len(), 2);
        assert_ne!(f.notifier.last_token(), first);
        // The first link stopped working.
        assert_matches!(
            f.service.verify_email(&first).await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    #[tokio::test]
    async fn sign_up_and_resend_share_the_limit() {
        let f = fixture();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_ok!(f.service.resend_verification(&email()).await);
        assert_ok!(f.service.sign_up(&sign_up_request()).await);
        assert_eq!(f.notifier.sent().len(), 3);

        assert_ok!(f.service.resend_verification(&email()).await);
        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.notifier.sent().len(), 3);
        assert_eq!(f.datastore.token_count(), 3);
    }

    #[tokio::test]
    async fn a_sign_up_over_the_limit_creates_nothing_and_still_succeeds() {
        let f = signed_up().await;
        f.service.resend_verification(&email()).await.unwrap();
        f.service.resend_verification(&email()).await.unwrap();

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert_eq!(f.notifier.sent().len(), 3);
    }

    #[tokio::test]
    async fn resend_sends_a_fresh_link_to_an_unverified_publisher() {
        let f = signed_up().await;
        let first = f.notifier.last_token();

        assert_ok!(f.service.resend_verification(&email()).await);

        assert_eq!(f.notifier.sent().len(), 2);
        assert_ne!(f.notifier.last_token(), first);
        assert_ok!(f.service.verify_email(&f.notifier.last_token()).await);
    }

    #[tokio::test]
    async fn resend_does_nothing_for_an_active_account() {
        let f = fixture();
        f.datastore
            .with_account(&Account::owner(email()), "another password!");

        assert_ok!(f.service.resend_verification(&email()).await);

        assert!(f.notifier.sent().is_empty());
        assert_eq!(f.datastore.token_count(), 0);
    }

    #[tokio::test]
    async fn resend_does_nothing_for_an_unknown_address() {
        let f = fixture();

        assert_ok!(f.service.resend_verification(&email()).await);

        assert!(f.notifier.sent().is_empty());
        assert!(f.datastore.accounts().is_empty());
    }

    #[tokio::test]
    async fn verify_email_activates_the_account_once() {
        let f = signed_up().await;
        let token = f.notifier.last_token();

        assert_ok!(f.service.verify_email(&token).await);

        let account = f.datastore.accounts().remove(0);
        assert_eq!(account.status(), AccountStatus::Active);
        assert_eq!(account.role(), Role::Publisher);
        let audit = f.datastore.audit();
        assert_eq!(
            audit.last().unwrap().action(),
            AuditAction::PublisherEmailVerified
        );
        assert_eq!(audit.last().unwrap().actor(), &Actor::Account(account.id()));
        assert_matches!(
            f.service.verify_email(&token).await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    #[tokio::test]
    async fn an_unknown_token_is_unknown() {
        let f = signed_up().await;

        assert_matches!(
            f.service.verify_email(&VerificationToken::generate()).await,
            Err(VerifyEmailError::UnknownToken)
        );
    }

    #[tokio::test]
    async fn an_expired_token_is_expired() {
        let f = signed_up().await;
        f.datastore.expire_tokens();

        assert_matches!(
            f.service.verify_email(&f.notifier.last_token()).await,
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
            NoInvites,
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
            .verify_email(&f.notifier.last_token())
            .await
            .unwrap();
        assert_ok!(access.login(&login).await);
    }

    #[tokio::test]
    async fn a_failed_send_does_not_roll_back_sign_up() {
        let f = fixture();
        f.notifier.set_failing(true);

        assert_ok!(f.service.sign_up(&sign_up_request()).await);

        assert_eq!(f.datastore.accounts().len(), 1);
        assert_eq!(f.datastore.token_count(), 1);
        assert!(f.notifier.sent().is_empty());

        f.notifier.set_failing(false);
        assert_ok!(f.service.resend_verification(&email()).await);
        assert_ok!(f.service.verify_email(&f.notifier.last_token()).await);
        assert_err!(f.service.verify_email(&VerificationToken::generate()).await);
    }
}
