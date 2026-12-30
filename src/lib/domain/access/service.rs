/*!
Module `service` provides the canonical implementation of the [AuthenticationServicePort] and
[AdminServicePort] ports. All access-domain logic is defined here.
*/

use crate::domain::access::entities::account::{Account, ReinviteRefused};
use crate::domain::access::entities::id::SessionId;
use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::access_datastore::{
    AcceptInviteStoreError, AccessDatastorePort, InsertOwnerError, RemoveAccountStoreError,
    RotateOutcome, SaveInviteError, StartSessionError, TakeOverSignUpError,
};
use crate::domain::access::ports::access_tokens::AccessTokensPort;
use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::accept_invite_request::{
    AcceptInviteError, AcceptInviteRequest,
};
use crate::domain::access::ports::dto::admin::{
    CreateOwnerError, CreateOwnerRequest, InviteAdminError, ListAccountsError, ListedAccount,
    RemoveAccountError, ResetPasswordError, ResetPasswordRequest, RevokeInviteError,
};
use crate::domain::access::ports::dto::authenticated_account::{
    AuthenticatedAccount, PublisherStanding,
};
use crate::domain::access::ports::dto::login_request::{
    AuthenticateError, IssuedTokens, LoginError, LoginRequest, LogoutError, RefreshError,
};
use crate::domain::access::ports::password_hasher::PasswordHasherPort;
use crate::domain::access::values::{
    AccountStatus, InviteExpiry, InviteToken, LoginRateLimit, PasswordHash, RefreshToken,
    RefreshTokenLifetime, Role,
};
use crate::domain::audit::{Actor, AuditAction, AuditEvent, Resource};
use crate::domain::outbox::ports::message_tokens::MessageTokensPort;
use crate::domain::outbox::values::outbox_message::OutboxMessage;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};

/// Canonical implementation of the [AuthenticationServicePort] and [AdminServicePort] ports,
/// through which the access domain is consumed.
#[derive(Debug, Clone)]
pub struct AccessService<D, H, T, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    T: AccessTokensPort,
    K: MessageTokensPort,
{
    datastore: D,
    hasher: H,
    tokens: T,
    message_tokens: K,
    login_limit: LoginRateLimit,
    invite_expiry: InviteExpiry,
    refresh_lifetime: RefreshTokenLifetime,
}

impl<D, H, T, K> AccessService<D, H, T, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    T: AccessTokensPort,
    K: MessageTokensPort,
{
    pub fn new(
        datastore: D,
        hasher: H,
        tokens: T,
        message_tokens: K,
        login_limit: LoginRateLimit,
        invite_expiry: InviteExpiry,
        refresh_lifetime: RefreshTokenLifetime,
    ) -> Self {
        Self {
            datastore,
            hasher,
            tokens,
            message_tokens,
            login_limit,
            invite_expiry,
            refresh_lifetime,
        }
    }

    /// A Refresh Token that was already replaced was presented, so the chain was copied: revoke
    /// the whole Session.
    async fn revoke_for_reuse(
        &self,
        account_id: &AccountId,
        session_id: &SessionId,
    ) -> Result<(), anyhow::Error> {
        let event = AuditEvent::now(
            Actor::Account(*account_id),
            AuditAction::SessionRevoked,
            Resource::session(&session_id.as_uuid()),
        )
        .with_detail("reason", "refresh_token_reuse");
        self.datastore.revoke_session(session_id, &event).await
    }

    /// Start a Session for `account`, whose password a login just checked against `verified`.
    /// `None` when the Account was removed or its password reset since the check: the datastore
    /// refuses the Session then, so a login that raced either never outlives it.
    async fn start_session(
        &self,
        account: &Account,
        verified: &PasswordHash,
        now: DateTime<Utc>,
    ) -> Result<Option<IssuedTokens>, anyhow::Error> {
        let session_id = SessionId::new();
        let refresh = RefreshToken::generate();
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::SessionStarted,
            Resource::session(&session_id.as_uuid()),
        );
        match self
            .datastore
            .start_session(
                &account.id(),
                verified,
                &session_id,
                &refresh,
                self.refresh_lifetime.expires_at(&now),
                &event,
            )
            .await
        {
            Ok(()) => {}
            Err(StartSessionError::NoLongerValid) => {
                tracing::debug!("the account was removed or its password reset during the login");
                return Ok(None);
            }
            Err(StartSessionError::Unknown(e)) => return Err(e),
        }
        let access = self.tokens.issue(&account.id(), &session_id, now)?;
        Ok(Some(IssuedTokens { access, refresh }))
    }

    /// The outbox message that owes `account`'s Invite email, and the Invite Token derived from
    /// its id. The Invite is stored under the message's id with only the token's digest, so the
    /// relay finds it and derives the same token again when it sends.
    fn invite_message(
        &self,
        account: &Account,
    ) -> Result<(OutboxMessage<AccessOutbox>, InviteToken), anyhow::Error> {
        let message = OutboxMessage::new(AccessOutbox::AdminInvite {
            account_id: account.id(),
        });
        let derived = self.message_tokens.derive(&message.id());
        let token = InviteToken::new(derived.as_str())
            .map_err(|_| anyhow::anyhow!("the derived invite token is not well formed"))?;
        Ok((message, token))
    }

    /// Commit the new Invite for `account`, with the outbox message that owes its email, in one
    /// write. Every path that invites goes through here. The relay sends the email after the
    /// commit, so an email provider that is down never fails or delays an Invite.
    ///
    /// # Errors
    ///
    /// - [SaveInviteError::EmailTaken] if `account` is new and another Account took its Email
    ///   Address first. Nothing was stored.
    /// - [SaveInviteError::StatusChanged] if the Account is no longer in `read_status`, the
    ///   Account Status the caller read. Nothing was stored.
    /// - [SaveInviteError::Unknown] for any other failure to store the Invite.
    async fn issue_invite(
        &self,
        caller: &AuthenticatedAccount,
        account: &Account,
        read_status: Option<AccountStatus>,
        action: AuditAction,
    ) -> Result<(), SaveInviteError> {
        let now = Utc::now();
        let (message, token) = self.invite_message(account)?;
        let event = AuditEvent::now(caller.actor(), action, Resource::account(&account.id()));
        self.datastore
            .save_invite(
                account,
                read_status,
                &token,
                &caller.account.id(),
                self.invite_expiry.expires_at(&now),
                &event,
                &message,
            )
            .await
    }

    /// Takes over the abandoned sign-up that `account` was, now an Invited Admin, and records its
    /// Invite. The datastore judges, under the Account's lock, that no verification link is live.
    async fn take_over_sign_up(
        &self,
        caller: &AuthenticatedAccount,
        account: &Account,
    ) -> Result<(), TakeOverSignUpError> {
        let now = Utc::now();
        let (message, token) = self.invite_message(account)?;
        let event = AuditEvent::now(
            caller.actor(),
            AuditAction::AccountInvited,
            Resource::account(&account.id()),
        )
        .with_detail("took_over", "abandoned_publisher_sign_up");
        self.datastore
            .take_over_abandoned_sign_up(
                account,
                &token,
                &caller.account.id(),
                self.invite_expiry.expires_at(&now),
                now,
                &event,
                &message,
            )
            .await
    }
}

impl<D, H, T, K> AdminServicePort for AccessService<D, H, T, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    T: AccessTokensPort,
    K: MessageTokensPort,
{
    #[tracing::instrument(name = "Create owner", skip_all)]
    async fn create_owner(&self, req: &CreateOwnerRequest) -> Result<Account, CreateOwnerError> {
        let hash = self.hasher.hash(req.password()).await?;
        let account = Account::owner(req.email().clone());
        let event = AuditEvent::now(
            Actor::Cli {
                os_user: req.os_user().to_string(),
            },
            AuditAction::OwnerCreated,
            Resource::account(&account.id()),
        );
        match self.datastore.insert_owner(&account, &hash, &event).await {
            Ok(()) => Ok(account),
            Err(InsertOwnerError::EmailTaken) => Err(CreateOwnerError::AccountExists),
            Err(InsertOwnerError::Unknown(e)) => Err(CreateOwnerError::Unknown(e)),
        }
    }

    #[tracing::instrument(name = "Reset password", skip_all)]
    async fn reset_password(&self, req: &ResetPasswordRequest) -> Result<(), ResetPasswordError> {
        let account = self
            .datastore
            .find_account_by_email(req.email())
            .await?
            .filter(Account::is_active)
            .ok_or(ResetPasswordError::NoActiveAccount)?;
        let hash = self.hasher.hash(req.password()).await?;
        let event = AuditEvent::now(
            Actor::Cli {
                os_user: req.os_user().to_string(),
            },
            AuditAction::PasswordReset,
            Resource::account(&account.id()),
        );
        self.datastore
            .set_password(&account.id(), &hash, &event)
            .await?;
        Ok(())
    }

    #[tracing::instrument(name = "Invite admin", skip_all)]
    async fn invite_admin(
        &self,
        caller: &AuthenticatedAccount,
        email: &EmailAddress,
    ) -> Result<Account, InviteAdminError> {
        if !may_manage_admins(caller) {
            return Err(InviteAdminError::Forbidden);
        }
        // A concurrent write can change the Account between the lookup and the save: a first
        // Invite of the same email, a removal, or an acceptance. The save then refuses, and
        // looking again decides from the new state, as this Invite would have a moment later.
        for _ in 0..2 {
            let found = self.datastore.find_account_by_email(email).await?;
            let read_status = found.as_ref().map(Account::status);
            let (account, action) = match found {
                None => (
                    Account::invited_admin(email.clone()),
                    AuditAction::AccountInvited,
                ),
                // An Unverified Publisher's sign-up, if abandoned, is taken over: no one proved
                // they hold the address, so it must not block an Admin's Invite for ever.
                Some(mut account)
                    if account.role() == Role::Publisher
                        && account.status() == AccountStatus::Unverified =>
                {
                    account
                        .take_over_abandoned_sign_up()
                        .map_err(|_| InviteAdminError::IsPublisher)?;
                    match self.take_over_sign_up(caller, &account).await {
                        Ok(()) => return Ok(account),
                        Err(TakeOverSignUpError::SignUpPending) => {
                            return Err(InviteAdminError::SignUpPending);
                        }
                        Err(TakeOverSignUpError::StatusChanged) => {
                            tracing::debug!("the sign-up changed while taking it over");
                            continue;
                        }
                        Err(TakeOverSignUpError::Unknown(e)) => return Err(e.into()),
                    }
                }
                // The Account decides whether it can be invited again: never while Active, and
                // never when it is a verified or Removed Publisher.
                Some(mut account) => {
                    let action = if account.status() == AccountStatus::Invited {
                        AuditAction::InviteResent
                    } else {
                        AuditAction::AccountInvited
                    };
                    account.reinvite().map_err(|e| match e {
                        ReinviteRefused::AlreadyActive => InviteAdminError::AlreadyActive,
                        ReinviteRefused::Publisher => InviteAdminError::IsPublisher,
                    })?;
                    (account, action)
                }
            };
            match self
                .issue_invite(caller, &account, read_status, action)
                .await
            {
                Ok(()) => return Ok(account),
                Err(SaveInviteError::EmailTaken | SaveInviteError::StatusChanged) => {
                    tracing::debug!("the account changed while inviting; looking again");
                }
                Err(SaveInviteError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(anyhow::anyhow!("the account kept changing while inviting").into())
    }

    #[tracing::instrument(name = "Resend invite", skip_all)]
    async fn resend_invite(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), InviteAdminError> {
        if !may_manage_admins(caller) {
            return Err(InviteAdminError::Forbidden);
        }
        // A removal or acceptance can commit between the read and the save, which then refuses;
        // reading again answers from the new state (NotFound or AlreadyActive).
        for _ in 0..2 {
            let account = self
                .datastore
                .find_account(id)
                .await?
                .ok_or(InviteAdminError::NotFound)?;
            match account.status() {
                AccountStatus::Active => return Err(InviteAdminError::AlreadyActive),
                // An Unverified Account has no Invite to resend.
                AccountStatus::Removed | AccountStatus::Unverified => {
                    return Err(InviteAdminError::NotFound);
                }
                AccountStatus::Invited => {}
            }
            match self
                .issue_invite(
                    caller,
                    &account,
                    Some(AccountStatus::Invited),
                    AuditAction::InviteResent,
                )
                .await
            {
                Ok(()) => return Ok(()),
                Err(SaveInviteError::StatusChanged) => {
                    tracing::debug!("the account changed while resending; reading again");
                }
                // The Account is stored already, so its Email Address is its own.
                Err(SaveInviteError::EmailTaken) => {
                    return Err(anyhow::anyhow!(
                        "account {} could not keep its email address",
                        id.as_uuid()
                    )
                    .into());
                }
                Err(SaveInviteError::Unknown(e)) => return Err(e.into()),
            }
        }
        Err(anyhow::anyhow!("account {} kept changing while resending", id.as_uuid()).into())
    }

    #[tracing::instrument(name = "Revoke invite", skip_all)]
    async fn revoke_invite(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), RevokeInviteError> {
        if !may_manage_admins(caller) {
            return Err(RevokeInviteError::Forbidden);
        }
        self.datastore
            .find_account(id)
            .await?
            .filter(|account| account.status() == AccountStatus::Invited)
            .ok_or(RevokeInviteError::NotFound)?;
        let event = AuditEvent::now(
            caller.actor(),
            AuditAction::InviteRevoked,
            Resource::account(id),
        );
        self.datastore.revoke_invites(id, &event).await?;
        Ok(())
    }

    #[tracing::instrument(name = "Remove account", skip_all)]
    async fn remove_account(
        &self,
        caller: &AuthenticatedAccount,
        id: &AccountId,
    ) -> Result<(), RemoveAccountError> {
        if !may_manage_admins(caller) {
            return Err(RemoveAccountError::Forbidden);
        }
        let mut account = self
            .datastore
            .find_account(id)
            .await?
            .ok_or(RemoveAccountError::NotFound)?;
        if account.status() == AccountStatus::Removed {
            return Ok(());
        }
        account.remove();
        let event = AuditEvent::now(
            caller.actor(),
            AuditAction::AccountRemoved,
            Resource::account(id),
        );
        match self.datastore.remove_account(&account, &event).await {
            Ok(()) => Ok(()),
            Err(RemoveAccountStoreError::LastOwner) => Err(RemoveAccountError::LastOwner),
            Err(RemoveAccountStoreError::Unknown(e)) => Err(RemoveAccountError::Unknown(e)),
        }
    }

    #[tracing::instrument(name = "List accounts", skip_all)]
    async fn list_accounts(
        &self,
        caller: &AuthenticatedAccount,
    ) -> Result<Vec<ListedAccount>, ListAccountsError> {
        if !may_manage_admins(caller) {
            return Err(ListAccountsError::Forbidden);
        }
        Ok(self.datastore.list_accounts().await?)
    }
}

fn may_manage_admins(caller: &AuthenticatedAccount) -> bool {
    caller.account.role().can_manage_admins()
}

impl<D, H, T, K> AuthenticationServicePort for AccessService<D, H, T, K>
where
    D: AccessDatastorePort,
    H: PasswordHasherPort,
    T: AccessTokensPort,
    K: MessageTokensPort,
{
    #[tracing::instrument(name = "Log in", skip_all)]
    async fn login(&self, req: &LoginRequest) -> Result<IssuedTokens, LoginError> {
        let now = Utc::now();
        let period_start = self.login_limit.period_start(&now);

        let failures = self
            .datastore
            .find_login_failures(req.email(), period_start)
            .await?;
        if let Some(retry_at) = self.login_limit.next_allowed_at(&failures, &now) {
            return Err(LoginError::TooManyAttempts { retry_at });
        }

        // Recorded as a failure before the password is checked, so every attempt still being
        // checked counts toward the limit, however many arrive at once.
        let attempt = self
            .datastore
            .record_login_attempt(req.email(), now, period_start)
            .await?;

        // Check the password whether or not there is an Account to check it against, and whether
        // or not it may log in, so the time taken tells nothing about which it is.
        let account = self.datastore.find_account_by_email(req.email()).await?;
        let hash = match &account {
            Some(account) => self.datastore.find_password_hash(&account.id()).await?,
            None => None,
        };
        let password_matches = self.hasher.verify(req.password(), hash.as_ref()).await?;
        let verified = match (account, hash) {
            (Some(account), Some(hash)) if password_matches && account.is_active() => {
                Some((account, hash))
            }
            _ => None,
        };

        let Some((account, hash)) = verified else {
            return Err(LoginError::InvalidCredentials);
        };
        let tokens = self
            .start_session(&account, &hash, now)
            .await?
            .ok_or(LoginError::InvalidCredentials)?;
        self.datastore
            .mark_login_attempt_succeeded(&attempt)
            .await?;
        Ok(tokens)
    }

    #[tracing::instrument(name = "Refresh", skip_all)]
    async fn refresh(&self, token: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
        let now = Utc::now();
        let stored = self
            .datastore
            .find_refresh_token(token)
            .await?
            .ok_or(RefreshError::InvalidRefreshToken)?;
        if stored.revoked || stored.expires_at <= now {
            return Err(RefreshError::InvalidRefreshToken);
        }
        if stored.replaced {
            self.revoke_for_reuse(&stored.account_id, &stored.session_id)
                .await?;
            return Err(RefreshError::InvalidRefreshToken);
        }
        let account = self.datastore.find_account(&stored.account_id).await?;
        if !account.is_some_and(|account| account.is_active()) {
            return Err(RefreshError::InvalidRefreshToken);
        }

        let refresh = RefreshToken::generate();
        let outcome = self
            .datastore
            .rotate_refresh_token(token, &refresh, self.refresh_lifetime.expires_at(&now))
            .await?;
        if outcome == RotateOutcome::NotCurrent {
            // Another request replaced the token between the lookup and the rotation.
            self.revoke_for_reuse(&stored.account_id, &stored.session_id)
                .await?;
            return Err(RefreshError::InvalidRefreshToken);
        }
        let access = self
            .tokens
            .issue(&stored.account_id, &stored.session_id, now)?;
        Ok(IssuedTokens { access, refresh })
    }

    #[tracing::instrument(name = "Log out", skip_all)]
    async fn logout(&self, token: &RefreshToken) -> Result<(), LogoutError> {
        let Some(stored) = self.datastore.find_refresh_token(token).await? else {
            return Ok(());
        };
        if stored.revoked {
            return Ok(());
        }
        let event = AuditEvent::now(
            Actor::Account(stored.account_id),
            AuditAction::SessionEnded,
            Resource::session(&stored.session_id.as_uuid()),
        );
        self.datastore
            .revoke_session(&stored.session_id, &event)
            .await?;
        Ok(())
    }

    #[tracing::instrument(name = "Authenticate", skip_all)]
    async fn authenticate(&self, bearer: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
        let claims = self
            .tokens
            .verify(bearer, Utc::now())
            .map_err(|_| AuthenticateError::Unauthenticated)?;
        let account = self
            .datastore
            .find_live_session_account(&claims.session_id)
            .await?
            .filter(|account| account.id() == claims.account_id && account.is_active())
            .ok_or(AuthenticateError::Unauthenticated)?;
        // Read on every request, so a suspension applies to Access Tokens already issued.
        let publisher = if account.role() == Role::Publisher {
            self.datastore
                .find_publisher_profile(&account.id())
                .await?
                .map(|profile| PublisherStanding {
                    review_status: profile.review_status,
                })
        } else {
            None
        };
        Ok(AuthenticatedAccount {
            account,
            session_id: claims.session_id,
            publisher,
        })
    }

    #[tracing::instrument(name = "Accept invite", skip_all)]
    async fn accept_invite(&self, req: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
        let (invite, mut account) = self
            .datastore
            .find_usable_invite(req.token(), Utc::now())
            .await?
            .ok_or(AcceptInviteError::InvalidInvite)?;
        account
            .activate()
            .map_err(|_| AcceptInviteError::InvalidInvite)?;
        let hash = self.hasher.hash(req.password()).await?;
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::AccountActivated,
            Resource::account(&account.id()),
        );
        match self
            .datastore
            .accept_invite(invite, &account, &hash, &event)
            .await
        {
            Ok(()) => Ok(()),
            Err(AcceptInviteStoreError::NoLongerUsable) => Err(AcceptInviteError::InvalidInvite),
            Err(AcceptInviteStoreError::Unknown(e)) => Err(AcceptInviteError::Unknown(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AccessService;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
    use crate::domain::access::entities::publisher_profile::PublisherProfile;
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
    use crate::domain::access::ports::admin_service::AdminServicePort;
    use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
    use crate::domain::access::ports::dto::accept_invite_request::{
        AcceptInviteError, AcceptInviteRequest,
    };
    use crate::domain::access::ports::dto::admin::ListedAccount;
    use crate::domain::access::ports::dto::admin::{
        CreateOwnerError, CreateOwnerRequest, InviteAdminError, ListAccountsError,
        RemoveAccountError, ResetPasswordError, ResetPasswordRequest, RevokeInviteError,
    };
    use crate::domain::access::ports::dto::authenticated_account::{
        AuthenticatedAccount, PublisherStanding,
    };
    use crate::domain::access::ports::dto::login_request::{
        AuthenticateError, LoginError, LoginRequest, RefreshError,
    };
    use crate::domain::access::ports::dto::publisher::PublisherDetail;
    use crate::domain::access::ports::password_hasher::PasswordHasherPort;
    use crate::domain::access::values::{
        AccessToken, AccountStatus, DisplayName, InviteExpiry, InviteToken, IssuedAccessToken,
        LoginRateLimit, Password, PasswordHash, RefreshToken, RefreshTokenLifetime, ReviewStatus,
        Role, VerificationToken,
    };
    use crate::domain::audit::{Actor, AuditAction, AuditEvent};
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::domain::outbox::ports::message_tokens::{DerivedToken, MessageTokensPort};
    use crate::domain::outbox::values::ids::OutboxMessageId;
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use crate::domain::outbox::values::outbox_message::OutboxMessage;
    use crate::domain::outbox::values::outbox_payload::OutboxPayload;
    use crate::domain::shared::ids::{AccountId, NewsletterId};
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use claims::{assert_matches, assert_none, assert_ok, assert_some};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct StoredSession {
        account_id: AccountId,
        revoked: bool,
    }

    #[derive(Debug, Clone)]
    struct StoredToken {
        token: RefreshToken,
        session_id: SessionId,
        account_id: AccountId,
        expires_at: DateTime<Utc>,
        replaced: bool,
        revoked: bool,
    }

    #[derive(Debug, Clone)]
    struct StoredInvite {
        id: InviteId,
        account_id: AccountId,
        token: InviteToken,
        expires_at: DateTime<Utc>,
        used: bool,
        revoked: bool,
    }

    impl StoredInvite {
        /// Neither used nor revoked, and not yet expired: the port's meaning of "usable".
        fn is_usable(&self, now: DateTime<Utc>) -> bool {
            !self.used && !self.revoked && now < self.expires_at
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct Attempt {
        id: LoginAttemptId,
        succeeded: bool,
        at: DateTime<Utc>,
    }

    /// A concurrent write that lands right after login reads the password hash, while the
    /// password is being checked.
    #[derive(Debug, Clone)]
    enum Interleaved {
        ResetPassword(PasswordHash),
        Remove,
    }

    #[derive(Debug, Default)]
    struct State {
        accounts: Vec<Account>,
        hashes: Vec<(AccountId, PasswordHash)>,
        invites: Vec<StoredInvite>,
        /// Every outbox message recorded, in order, with the Invite it came with.
        outbox: Vec<(OutboxMessageId, AccessOutbox)>,
        sessions: Vec<(SessionId, StoredSession)>,
        tokens: Vec<StoredToken>,
        attempts: Vec<(EmailAddress, Attempt)>,
        audit: Vec<AuditEvent>,
        after_password_read: Option<Interleaved>,
        /// An Invited Account a concurrent first Invite of the same email stores just before the
        /// next save of an Invite.
        before_next_invite_save: Option<Account>,
        profiles: Vec<PublisherProfile>,
        /// Each Newsletter's id, owning Account and status: all removal needs of them.
        newsletters: Vec<(NewsletterId, AccountId, NewsletterStatus)>,
        /// Each Verification Token's Account, expiry, and whether it is neither used nor
        /// replaced: all a takeover needs of them.
        verification_links: Vec<(AccountId, DateTime<Utc>, bool)>,
        /// A resend that commits a fresh link for the Account just before the next takeover.
        before_next_takeover: Option<(AccountId, DateTime<Utc>)>,
    }

    fn same_email(a: &EmailAddress, b: &EmailAddress) -> bool {
        a.as_ref().eq_ignore_ascii_case(b.as_ref())
    }

    /// In-memory adapter for [AccessDatastorePort]: everything behind one lock, so each method is
    /// atomic, as a transaction is.
    #[derive(Debug, Clone, Default)]
    struct InMemoryAccessDatastore {
        state: Arc<Mutex<State>>,
    }

    impl InMemoryAccessDatastore {
        fn with_account(&self, account: &Account, password: Option<&str>) {
            let mut state = self.state.lock().unwrap();
            state.accounts.push(account.clone());
            if let Some(password) = password {
                state
                    .hashes
                    .push((account.id(), PasswordHash::new(format!("hash:{password}"))));
            }
        }

        fn audit(&self) -> Vec<AuditEvent> {
            self.state.lock().unwrap().audit.clone()
        }

        /// The outbox messages recorded so far, oldest first.
        fn messages(&self) -> Vec<(OutboxMessageId, AccessOutbox)> {
            self.state.lock().unwrap().outbox.clone()
        }

        fn with_profile(&self, profile: &PublisherProfile) {
            let mut state = self.state.lock().unwrap();
            state
                .profiles
                .retain(|p| p.account_id != profile.account_id);
            state.profiles.push(profile.clone());
        }

        fn with_newsletter(&self, id: NewsletterId, owner: AccountId, status: NewsletterStatus) {
            self.state
                .lock()
                .unwrap()
                .newsletters
                .push((id, owner, status));
        }

        fn newsletter_status(&self, id: NewsletterId) -> NewsletterStatus {
            let state = self.state.lock().unwrap();
            state
                .newsletters
                .iter()
                .find(|(n, _, _)| *n == id)
                .unwrap()
                .2
        }

        /// The next save of an Invite finds `racer` already stored, with its own Invite, as if a
        /// concurrent first Invite of the same email committed first.
        fn before_next_invite_save(&self, racer: Account) {
            self.state.lock().unwrap().before_next_invite_save = Some(racer);
        }

        fn attempt_count(&self) -> usize {
            self.state.lock().unwrap().attempts.len()
        }

        fn session_count(&self) -> usize {
            self.state.lock().unwrap().sessions.len()
        }

        /// The next read of a password hash is followed by `write`, as if it committed
        /// concurrently.
        fn after_next_password_read(&self, write: Interleaved) {
            self.state.lock().unwrap().after_password_read = Some(write);
        }

        fn accounts(&self) -> Vec<Account> {
            self.state.lock().unwrap().accounts.clone()
        }

        fn invites_of(&self, id: &AccountId) -> Vec<StoredInvite> {
            let state = self.state.lock().unwrap();
            state
                .invites
                .iter()
                .filter(|i| &i.account_id == id)
                .cloned()
                .collect()
        }

        fn expire_invites(&self) {
            let mut state = self.state.lock().unwrap();
            for invite in state.invites.iter_mut() {
                invite.expires_at = Utc::now() - TimeDelta::seconds(1);
            }
        }

        fn failure_times(&self, email: &EmailAddress) -> Vec<DateTime<Utc>> {
            let state = self.state.lock().unwrap();
            state
                .attempts
                .iter()
                .filter(|(e, a)| same_email(e, email) && !a.succeeded)
                .map(|(_, a)| a.at)
                .collect()
        }

        fn token(&self, token: &RefreshToken) -> StoredToken {
            let state = self.state.lock().unwrap();
            state
                .tokens
                .iter()
                .find(|t| &t.token == token)
                .unwrap()
                .clone()
        }

        fn session_revoked(&self, id: &SessionId) -> bool {
            let state = self.state.lock().unwrap();
            state
                .sessions
                .iter()
                .find(|(s, _)| s == id)
                .unwrap()
                .1
                .revoked
        }

        fn revoke_account_sessions(state: &mut State, id: &AccountId) {
            for (session_id, session) in state.sessions.iter_mut() {
                if &session.account_id == id {
                    session.revoked = true;
                    for token in state
                        .tokens
                        .iter_mut()
                        .filter(|t| &t.session_id == session_id)
                    {
                        token.revoked = true;
                    }
                }
            }
        }

        fn store_account(state: &mut State, account: &Account) {
            match state.accounts.iter_mut().find(|a| a.id() == account.id()) {
                Some(existing) => *existing = account.clone(),
                None => state.accounts.push(account.clone()),
            }
        }

        /// A Verification Token for `id`, neither used nor replaced, expiring at `expires_at`.
        fn with_verification_link(&self, id: &AccountId, expires_at: DateTime<Utc>) {
            self.state
                .lock()
                .unwrap()
                .verification_links
                .push((*id, expires_at, true));
        }

        /// Whether `id` has a Verification Token neither used nor replaced that has not expired.
        fn has_live_verification_link(&self, id: &AccountId) -> bool {
            let now = Utc::now();
            self.state
                .lock()
                .unwrap()
                .verification_links
                .iter()
                .any(|(a, expires_at, usable)| a == id && *usable && *expires_at > now)
        }

        /// Just before the next takeover, a resend commits a link for `id` expiring at
        /// `expires_at`, as one that held the Account's lock first would.
        fn before_next_takeover_resend(&self, id: &AccountId, expires_at: DateTime<Utc>) {
            self.state.lock().unwrap().before_next_takeover = Some((*id, expires_at));
        }

        fn revoke_usable_invites(state: &mut State, id: &AccountId) {
            let now = Utc::now();
            for invite in state
                .invites
                .iter_mut()
                .filter(|i| &i.account_id == id && i.is_usable(now))
            {
                invite.revoked = true;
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
            Ok(state.accounts.iter().find(|a| &a.id() == id).cloned())
        }

        async fn find_password_hash(
            &self,
            id: &AccountId,
        ) -> Result<Option<PasswordHash>, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            let hash = state
                .hashes
                .iter()
                .find(|(a, _)| a == id)
                .map(|(_, h)| h.clone());
            match state.after_password_read.take() {
                Some(Interleaved::ResetPassword(new)) => {
                    state.hashes.retain(|(a, _)| a != id);
                    state.hashes.push((*id, new));
                    Self::revoke_account_sessions(&mut state, id);
                }
                Some(Interleaved::Remove) => {
                    if let Some(account) = state.accounts.iter_mut().find(|a| &a.id() == id) {
                        account.remove();
                    }
                    Self::revoke_account_sessions(&mut state, id);
                }
                None => {}
            }
            Ok(hash)
        }

        async fn list_accounts(&self) -> Result<Vec<ListedAccount>, anyhow::Error> {
            let accounts = self.state.lock().unwrap().accounts.clone();
            Ok(accounts
                .into_iter()
                .map(|account| ListedAccount {
                    account,
                    invite_email: None,
                })
                .collect())
        }

        async fn insert_owner(
            &self,
            account: &Account,
            hash: &PasswordHash,
            event: &AuditEvent,
        ) -> Result<(), InsertOwnerError> {
            let mut state = self.state.lock().unwrap();
            if state
                .accounts
                .iter()
                .any(|a| same_email(a.email(), account.email()))
            {
                return Err(InsertOwnerError::EmailTaken);
            }
            state.accounts.push(account.clone());
            state.hashes.push((account.id(), hash.clone()));
            state.audit.push(event.clone());
            Ok(())
        }

        async fn delete_verification_requests_before(
            &self,
            _before: DateTime<Utc>,
        ) -> Result<u64, anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn take_over_abandoned_sign_up(
            &self,
            account: &Account,
            token: &InviteToken,
            _invited_by: &AccountId,
            expires_at: DateTime<Utc>,
            now: DateTime<Utc>,
            event: &AuditEvent,
            message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), TakeOverSignUpError> {
            let mut state = self.state.lock().unwrap();
            if let Some((id, link_expires_at)) = state.before_next_takeover.take() {
                for link in state.verification_links.iter_mut().filter(|l| l.0 == id) {
                    link.2 = false;
                }
                state.verification_links.push((id, link_expires_at, true));
            }
            let still_a_sign_up = state.accounts.iter().any(|a| {
                a.id() == account.id()
                    && a.role() == Role::Publisher
                    && a.status() == AccountStatus::Unverified
            });
            if !still_a_sign_up {
                return Err(TakeOverSignUpError::StatusChanged);
            }
            let live = state
                .verification_links
                .iter()
                .any(|(a, link_expires_at, usable)| {
                    *a == account.id() && *usable && *link_expires_at > now
                });
            if live {
                return Err(TakeOverSignUpError::SignUpPending);
            }
            if state
                .newsletters
                .iter()
                .any(|(_, owner, _)| *owner == account.id())
            {
                return Err(anyhow::anyhow!("an unverified account owns newsletters").into());
            }
            state.audit.push(event.clone());
            Self::store_account(&mut state, account);
            state.profiles.retain(|p| p.account_id != account.id());
            for link in state
                .verification_links
                .iter_mut()
                .filter(|l| l.0 == account.id())
            {
                link.2 = false;
            }
            state.invites.push(StoredInvite {
                id: InviteId::from(message.id().as_uuid()),
                account_id: account.id(),
                token: token.clone(),
                expires_at,
                used: false,
                revoked: false,
            });
            state.outbox.push((message.id(), message.payload().clone()));
            Ok(())
        }

        async fn save_invite(
            &self,
            account: &Account,
            read_status: Option<AccountStatus>,
            token: &InviteToken,
            _invited_by: &AccountId,
            expires_at: DateTime<Utc>,
            event: &AuditEvent,
            message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), SaveInviteError> {
            let mut state = self.state.lock().unwrap();
            // A concurrent write that commits first: an Invite of the racer, or its removal.
            if let Some(racer) = state.before_next_invite_save.take() {
                Self::store_account(&mut state, &racer);
                if racer.status() == AccountStatus::Invited {
                    state.invites.push(StoredInvite {
                        id: InviteId::new(),
                        account_id: racer.id(),
                        token: InviteToken::generate(),
                        expires_at,
                        used: false,
                        revoked: false,
                    });
                } else {
                    Self::revoke_usable_invites(&mut state, &racer.id());
                }
            }
            let stored = state
                .accounts
                .iter()
                .find(|a| a.id() == account.id())
                .map(Account::status);
            if stored != read_status {
                return Err(SaveInviteError::StatusChanged);
            }
            let taken = state
                .accounts
                .iter()
                .any(|a| a.id() != account.id() && same_email(a.email(), account.email()));
            if taken {
                return Err(SaveInviteError::EmailTaken);
            }
            Self::store_account(&mut state, account);
            Self::revoke_usable_invites(&mut state, &account.id());
            state.invites.push(StoredInvite {
                id: InviteId::from(message.id().as_uuid()),
                account_id: account.id(),
                token: token.clone(),
                expires_at,
                used: false,
                revoked: false,
            });
            state.outbox.push((message.id(), message.payload().clone()));
            state.audit.push(event.clone());
            Ok(())
        }

        async fn revoke_invites(
            &self,
            id: &AccountId,
            event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            Self::revoke_usable_invites(&mut state, id);
            state.audit.push(event.clone());
            Ok(())
        }

        async fn find_usable_invite(
            &self,
            token: &InviteToken,
            now: DateTime<Utc>,
        ) -> Result<Option<(InviteId, Account)>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let invite = state
                .invites
                .iter()
                .find(|i| &i.token == token && i.is_usable(now));
            Ok(invite.and_then(|i| {
                let account = state.accounts.iter().find(|a| a.id() == i.account_id)?;
                Some((i.id, account.clone()))
            }))
        }

        async fn accept_invite(
            &self,
            invite: InviteId,
            account: &Account,
            hash: &PasswordHash,
            event: &AuditEvent,
        ) -> Result<(), AcceptInviteStoreError> {
            let mut state = self.state.lock().unwrap();
            let now = Utc::now();
            let stored = state.invites.iter_mut().find(|i| i.id == invite);
            match stored {
                Some(i) if i.is_usable(now) => i.used = true,
                _ => return Err(AcceptInviteStoreError::NoLongerUsable),
            }
            state.hashes.retain(|(a, _)| a != &account.id());
            state.hashes.push((account.id(), hash.clone()));
            Self::store_account(&mut state, account);
            Self::revoke_account_sessions(&mut state, &account.id());
            state.audit.push(event.clone());
            Ok(())
        }

        async fn remove_account(
            &self,
            account: &Account,
            event: &AuditEvent,
        ) -> Result<(), RemoveAccountStoreError> {
            let mut state = self.state.lock().unwrap();
            let other_owner = state
                .accounts
                .iter()
                .any(|a| a.id() != account.id() && a.is_active() && a.role() == Role::Owner);
            if account.role() == Role::Owner && !other_owner {
                return Err(RemoveAccountStoreError::LastOwner);
            }
            Self::store_account(&mut state, account);
            Self::revoke_account_sessions(&mut state, &account.id());
            Self::revoke_usable_invites(&mut state, &account.id());
            state.audit.push(event.clone());
            if account.role() == Role::Publisher {
                let mut unpublished = Vec::new();
                for (id, owner, status) in state.newsletters.iter_mut() {
                    if *owner == account.id() && *status == NewsletterStatus::Published {
                        *status = NewsletterStatus::Unpublished;
                        unpublished.push(UnpublishCause::OwnerRemoved.event(event, id));
                    }
                }
                state.audit.extend(unpublished);
            }
            Ok(())
        }

        async fn set_password(
            &self,
            id: &AccountId,
            hash: &PasswordHash,
            event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            state.hashes.retain(|(a, _)| a != id);
            state.hashes.push((*id, hash.clone()));
            Self::revoke_account_sessions(&mut state, id);
            state.audit.push(event.clone());
            Ok(())
        }

        async fn record_login_attempt(
            &self,
            email: &EmailAddress,
            at: DateTime<Utc>,
            prune_before: DateTime<Utc>,
        ) -> Result<LoginAttemptId, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            state.attempts.retain(|(_, a)| a.at >= prune_before);
            let id = LoginAttemptId::new();
            state.attempts.push((
                email.clone(),
                Attempt {
                    id,
                    succeeded: false,
                    at,
                },
            ));
            Ok(id)
        }

        async fn mark_login_attempt_succeeded(
            &self,
            id: &LoginAttemptId,
        ) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            if let Some((_, attempt)) = state.attempts.iter_mut().find(|(_, a)| &a.id == id) {
                attempt.succeeded = true;
            }
            Ok(())
        }

        async fn find_login_failures(
            &self,
            email: &EmailAddress,
            since: DateTime<Utc>,
        ) -> Result<Vec<DateTime<Utc>>, anyhow::Error> {
            let mut times: Vec<_> = self
                .failure_times(email)
                .into_iter()
                .filter(|at| *at >= since)
                .collect();
            times.sort();
            Ok(times)
        }

        async fn start_session(
            &self,
            account_id: &AccountId,
            verified: &PasswordHash,
            session_id: &SessionId,
            refresh_token: &RefreshToken,
            expires_at: DateTime<Utc>,
            event: &AuditEvent,
        ) -> Result<(), StartSessionError> {
            let mut state = self.state.lock().unwrap();
            let active = state
                .accounts
                .iter()
                .any(|a| &a.id() == account_id && a.is_active());
            let current = state
                .hashes
                .iter()
                .any(|(a, h)| a == account_id && h == verified);
            if !(active && current) {
                return Err(StartSessionError::NoLongerValid);
            }
            state.sessions.push((
                *session_id,
                StoredSession {
                    account_id: *account_id,
                    revoked: false,
                },
            ));
            state.tokens.push(StoredToken {
                token: refresh_token.clone(),
                session_id: *session_id,
                account_id: *account_id,
                expires_at,
                replaced: false,
                revoked: false,
            });
            state.audit.push(event.clone());
            Ok(())
        }

        async fn find_refresh_token(
            &self,
            token: &RefreshToken,
        ) -> Result<Option<StoredRefreshToken>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            Ok(state
                .tokens
                .iter()
                .find(|t| &t.token == token)
                .map(|t| StoredRefreshToken {
                    session_id: t.session_id,
                    account_id: t.account_id,
                    expires_at: t.expires_at,
                    replaced: t.replaced,
                    revoked: t.revoked,
                }))
        }

        async fn rotate_refresh_token(
            &self,
            old: &RefreshToken,
            new: &RefreshToken,
            expires_at: DateTime<Utc>,
        ) -> Result<RotateOutcome, anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            let Some(index) = state.tokens.iter().position(|t| &t.token == old) else {
                return Ok(RotateOutcome::NotCurrent);
            };
            if state.tokens[index].replaced || state.tokens[index].revoked {
                return Ok(RotateOutcome::NotCurrent);
            }
            state.tokens[index].replaced = true;
            let next = StoredToken {
                token: new.clone(),
                expires_at,
                replaced: false,
                revoked: false,
                ..state.tokens[index].clone()
            };
            state.tokens.push(next);
            Ok(RotateOutcome::Rotated)
        }

        async fn revoke_session(
            &self,
            id: &SessionId,
            event: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            let mut state = self.state.lock().unwrap();
            if let Some((_, session)) = state.sessions.iter_mut().find(|(s, _)| s == id) {
                session.revoked = true;
            }
            for token in state.tokens.iter_mut().filter(|t| &t.session_id == id) {
                token.revoked = true;
            }
            state.audit.push(event.clone());
            Ok(())
        }

        async fn find_live_session_account(
            &self,
            id: &SessionId,
        ) -> Result<Option<Account>, anyhow::Error> {
            let state = self.state.lock().unwrap();
            let Some((_, session)) = state.sessions.iter().find(|(s, _)| s == id) else {
                return Ok(None);
            };
            if session.revoked {
                return Ok(None);
            }
            Ok(state
                .accounts
                .iter()
                .find(|a| a.id() == session.account_id)
                .cloned())
        }

        async fn insert_publisher(
            &self,
            _account: &Account,
            _profile: &PublisherProfile,
            _token: &VerificationToken,
            _expires_at: DateTime<Utc>,
            _event: &AuditEvent,
            _message: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), InsertPublisherError> {
            Err(anyhow::anyhow!("publishers are tested in publisher_service").into())
        }

        async fn find_verification(
            &self,
            _token: &VerificationToken,
        ) -> Result<Option<StoredVerification>, anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn consume_verification(
            &self,
            _token: &VerificationToken,
            _account: &Account,
            _hash: &PasswordHash,
            _event: &AuditEvent,
        ) -> Result<(), ConsumeVerificationError> {
            Err(anyhow::anyhow!("publishers are tested in publisher_service").into())
        }

        async fn record_verification_request(
            &self,
            _email: &EmailAddress,
            _now: DateTime<Utc>,
            _period_start: DateTime<Utc>,
            _max: usize,
        ) -> Result<RequestOutcome, anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn replace_verification_token(
            &self,
            _id: &AccountId,
            _token: &VerificationToken,
            _expires_at: DateTime<Utc>,
            _event: &AuditEvent,
            _message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn enqueue_access_message(
            &self,
            _message: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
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
            _id: &AccountId,
        ) -> Result<Option<PublisherDetail>, anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn list_review_queue(
            &self,
            _status: Option<ReviewStatus>,
            _page: Page,
        ) -> Result<Vec<PublisherProfile>, anyhow::Error> {
            Err(anyhow::anyhow!(
                "publishers are tested in publisher_service"
            ))
        }

        async fn save_profile(
            &self,
            _profile: &PublisherProfile,
            _event: &AuditEvent,
            _expected_version: u64,
            _message: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), SaveProfileError> {
            Err(anyhow::anyhow!("publishers are tested in publisher_service").into())
        }

        async fn suspend_publisher(
            &self,
            _profile: &PublisherProfile,
            _event: &AuditEvent,
            _expected_version: u64,
            _message: &OutboxMessage<AccessOutbox>,
        ) -> Result<Vec<NewsletterId>, SaveProfileError> {
            Err(anyhow::anyhow!("publishers are tested in publisher_service").into())
        }
    }

    /// Hasher whose hash is `hash:<password>`, counting the checks it is asked to do. A check
    /// takes `delay`, as argon2 takes a while.
    #[derive(Debug, Clone, Default)]
    struct PlainHasher {
        verifications: Arc<AtomicUsize>,
        verifications_without_hash: Arc<AtomicUsize>,
        delay: Option<std::time::Duration>,
    }

    impl PasswordHasherPort for PlainHasher {
        async fn hash(&self, password: &Password) -> Result<PasswordHash, anyhow::Error> {
            Ok(PasswordHash::new(format!("hash:{}", password.expose())))
        }

        async fn verify(
            &self,
            password: &Password,
            hash: Option<&PasswordHash>,
        ) -> Result<bool, anyhow::Error> {
            self.verifications.fetch_add(1, Ordering::SeqCst);
            if let Some(delay) = self.delay {
                tokio::time::sleep(delay).await;
            }
            match hash {
                None => {
                    self.verifications_without_hash
                        .fetch_add(1, Ordering::SeqCst);
                    Ok(false)
                }
                Some(hash) => Ok(hash.as_ref() == format!("hash:{}", password.expose())),
            }
        }
    }

    /// Access Tokens that are just `<account>.<session>`; `bad` is the one invalid token.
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
            token: &str,
            _now: DateTime<Utc>,
        ) -> Result<AccessClaims, InvalidAccessToken> {
            let (account, session) = token.split_once('.').ok_or(InvalidAccessToken)?;
            let account: uuid::Uuid = account.parse().map_err(|_| InvalidAccessToken)?;
            let session: uuid::Uuid = session.parse().map_err(|_| InvalidAccessToken)?;
            Ok(AccessClaims {
                account_id: AccountId::from(account),
                session_id: SessionId::from(session),
            })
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

    /// The Invite Token the fake derives for `id`.
    fn invite_token_of(id: &OutboxMessageId) -> InviteToken {
        InviteToken::new(FakeMessageTokens.derive(id).as_str()).unwrap()
    }

    type TestService =
        AccessService<InMemoryAccessDatastore, PlainHasher, FakeTokens, FakeMessageTokens>;

    const PASSWORD: &str = "correct horse battery";

    struct Fixture {
        service: TestService,
        datastore: InMemoryAccessDatastore,
        hasher: PlainHasher,
    }

    fn fixture() -> Fixture {
        build_fixture(PlainHasher::default())
    }

    fn build_fixture(hasher: PlainHasher) -> Fixture {
        let datastore = InMemoryAccessDatastore::default();
        let service = AccessService::new(
            datastore.clone(),
            hasher.clone(),
            FakeTokens,
            FakeMessageTokens,
            LoginRateLimit::new(5, 15).unwrap(),
            InviteExpiry::from_hours(72).unwrap(),
            RefreshTokenLifetime::from_days(7).unwrap(),
        );
        Fixture {
            service,
            datastore,
            hasher,
        }
    }

    fn email() -> EmailAddress {
        EmailAddress::new("ada@example.com").unwrap()
    }

    fn password(raw: &str) -> Password {
        Password::new(raw).unwrap()
    }

    fn login_request(raw: &str) -> LoginRequest {
        LoginRequest::new(email(), password(raw))
    }

    fn active_owner(f: &Fixture) -> Account {
        let account = Account::owner(email());
        f.datastore.with_account(&account, Some(PASSWORD));
        account
    }

    fn removed(account: &Account) -> Account {
        let mut account = account.clone();
        account.remove();
        account
    }

    async fn logged_in(
        f: &Fixture,
    ) -> (
        Account,
        crate::domain::access::ports::dto::login_request::IssuedTokens,
    ) {
        let account = active_owner(f);
        let tokens = f.service.login(&login_request(PASSWORD)).await.unwrap();
        (account, tokens)
    }

    #[tokio::test]
    async fn login_with_the_right_password_starts_a_session() {
        let f = fixture();
        let account = active_owner(&f);

        let tokens = f.service.login(&login_request(PASSWORD)).await.unwrap();

        assert_eq!(tokens.access.expires_in_seconds, 900);
        // The attempt is recorded, and as a success, so it is not a failure.
        assert_eq!(f.datastore.attempt_count(), 1);
        assert!(f.datastore.failure_times(&email()).is_empty());
        let stored = f.datastore.token(&tokens.refresh);
        assert_eq!(stored.account_id, account.id());
        assert!(!stored.replaced && !stored.revoked);
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::SessionStarted);
        assert_eq!(audit[0].actor(), &Actor::Account(account.id()));
        assert_eq!(
            audit[0].resource().id(),
            stored.session_id.as_uuid().to_string()
        );
    }

    #[tokio::test]
    async fn login_with_a_wrong_password_is_invalid_credentials() {
        let f = fixture();
        active_owner(&f);

        let result = f.service.login(&login_request("not the password")).await;

        assert_matches!(result, Err(LoginError::InvalidCredentials));
        assert!(f.datastore.audit().is_empty());
        assert_eq!(f.datastore.failure_times(&email()).len(), 1);
    }

    #[tokio::test]
    async fn login_for_an_unknown_email_is_invalid_credentials_and_still_verifies() {
        let f = fixture();

        let result = f.service.login(&login_request(PASSWORD)).await;

        assert_matches!(result, Err(LoginError::InvalidCredentials));
        assert_eq!(
            f.hasher.verifications_without_hash.load(Ordering::SeqCst),
            1
        );
        assert_eq!(f.datastore.failure_times(&email()).len(), 1);
    }

    #[tokio::test]
    async fn login_for_an_invited_or_removed_account_is_invalid_credentials() {
        for account in [
            Account::invited_admin(email()),
            removed(&Account::owner(email())),
        ] {
            let f = fixture();
            // The password is right, but the Account may not log in.
            f.datastore.with_account(&account, Some(PASSWORD));

            let result = f.service.login(&login_request(PASSWORD)).await;

            assert_matches!(result, Err(LoginError::InvalidCredentials));
            assert_ne!(account.status(), AccountStatus::Active);
            // The password was still checked against the stored hash.
            assert_eq!(f.hasher.verifications.load(Ordering::SeqCst), 1);
            assert_eq!(
                f.hasher.verifications_without_hash.load(Ordering::SeqCst),
                0
            );
            assert_eq!(f.datastore.failure_times(&email()).len(), 1);
            assert!(f.datastore.audit().is_empty());
        }
    }

    #[tokio::test]
    async fn a_reset_or_removal_during_login_starts_no_session() {
        for write in [
            Interleaved::ResetPassword(PasswordHash::new("hash:a brand new password".into())),
            Interleaved::Remove,
        ] {
            let f = fixture();
            active_owner(&f);
            // It lands after login read the hash, while the old password is being checked.
            f.datastore.after_next_password_read(write.clone());

            let result = f.service.login(&login_request(PASSWORD)).await;

            assert_matches!(result, Err(LoginError::InvalidCredentials), "{write:?}");
            assert_eq!(f.datastore.session_count(), 0, "{write:?}");
            assert!(f.datastore.audit().is_empty(), "{write:?}");
            assert_eq!(f.datastore.failure_times(&email()).len(), 1, "{write:?}");
        }
    }

    #[tokio::test]
    async fn the_sixth_failure_within_fifteen_minutes_is_too_many_attempts() {
        let f = fixture();
        active_owner(&f);
        for _ in 0..5 {
            let result = f.service.login(&login_request("not the password")).await;
            assert_matches!(result, Err(LoginError::InvalidCredentials));
        }
        let first_failure = f.datastore.failure_times(&email())[0];
        let checked = f.hasher.verifications.load(Ordering::SeqCst);

        let result = f.service.login(&login_request(PASSWORD)).await;

        match result {
            Err(LoginError::TooManyAttempts { retry_at }) => {
                assert_eq!(retry_at, first_failure + TimeDelta::minutes(15));
            }
            other => panic!("expected TooManyAttempts, got {other:?}"),
        }
        assert_eq!(f.hasher.verifications.load(Ordering::SeqCst), checked);
    }

    #[tokio::test]
    async fn concurrent_logins_check_at_most_the_limit_of_passwords() {
        let hasher = PlainHasher {
            delay: Some(std::time::Duration::from_millis(20)),
            ..PlainHasher::default()
        };
        let f = build_fixture(hasher);
        active_owner(&f);

        // A burst that arrives while the first checks are still running.
        let mut logins = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let service = f.service.clone();
            logins.spawn(async move { service.login(&login_request("not the password")).await });
        }
        let results = logins.join_all().await;

        assert_eq!(f.hasher.verifications.load(Ordering::SeqCst), 5);
        let refused = results
            .iter()
            .filter(|r| matches!(r, Err(LoginError::TooManyAttempts { .. })))
            .count();
        assert_eq!(refused, 3);
    }

    #[tokio::test]
    async fn failures_count_across_letter_case_variants() {
        let f = fixture();
        active_owner(&f);
        let variants = [
            "Ada@Example.com",
            "ada@example.com",
            "ADA@EXAMPLE.COM",
            "aDa@example.com",
            "ada@EXAMPLE.com",
        ];
        for variant in variants {
            let req = LoginRequest::new(
                EmailAddress::new(variant).unwrap(),
                password("wrong password!"),
            );
            assert_matches!(
                f.service.login(&req).await,
                Err(LoginError::InvalidCredentials)
            );
        }
        let checked = f.hasher.verifications.load(Ordering::SeqCst);

        let sixth = LoginRequest::new(
            EmailAddress::new("aDA@example.COM").unwrap(),
            password(PASSWORD),
        );
        let result = f.service.login(&sixth).await;

        assert_matches!(result, Err(LoginError::TooManyAttempts { .. }));
        assert_eq!(f.hasher.verifications.load(Ordering::SeqCst), checked);
    }

    #[tokio::test]
    async fn refresh_rotates_the_token() {
        let f = fixture();
        let (account, first) = logged_in(&f).await;

        let second = f.service.refresh(&first.refresh).await.unwrap();

        assert_ne!(second.refresh, first.refresh);
        assert!(f.datastore.token(&first.refresh).replaced);
        let new = f.datastore.token(&second.refresh);
        assert!(!new.replaced && !new.revoked);
        assert_eq!(new.account_id, account.id());
        assert_eq!(new.session_id, f.datastore.token(&first.refresh).session_id);
        assert!(new.expires_at > Utc::now() + TimeDelta::days(6));
        assert_eq!(second.access.expires_in_seconds, 900);
    }

    #[tokio::test]
    async fn presenting_a_replaced_refresh_token_revokes_the_session() {
        let f = fixture();
        let (account, first) = logged_in(&f).await;
        let second = f.service.refresh(&first.refresh).await.unwrap();
        let session_id = f.datastore.token(&first.refresh).session_id;

        let result = f.service.refresh(&first.refresh).await;

        assert_matches!(result, Err(RefreshError::InvalidRefreshToken));
        assert!(f.datastore.session_revoked(&session_id));
        let revoked: Vec<_> = f
            .datastore
            .audit()
            .into_iter()
            .filter(|e| e.action() == AuditAction::SessionRevoked)
            .collect();
        assert_eq!(revoked.len(), 1);
        assert_eq!(revoked[0].actor(), &Actor::Account(account.id()));
        assert_eq!(revoked[0].resource().id(), session_id.as_uuid().to_string());
        assert_eq!(
            revoked[0].details().get("reason").map(String::as_str),
            Some("refresh_token_reuse")
        );
        assert_matches!(
            f.service.refresh(&second.refresh).await,
            Err(RefreshError::InvalidRefreshToken)
        );
    }

    #[tokio::test]
    async fn refresh_with_an_unknown_token_is_invalid() {
        let f = fixture();

        let result = f.service.refresh(&RefreshToken::generate()).await;

        assert_matches!(result, Err(RefreshError::InvalidRefreshToken));
    }

    #[tokio::test]
    async fn refresh_for_a_removed_account_is_invalid() {
        let f = fixture();
        let (account, tokens) = logged_in(&f).await;
        f.datastore
            .state
            .lock()
            .unwrap()
            .accounts
            .iter_mut()
            .for_each(|a| *a = removed(&account));

        let result = f.service.refresh(&tokens.refresh).await;

        assert_matches!(result, Err(RefreshError::InvalidRefreshToken));
        assert!(!f.datastore.token(&tokens.refresh).replaced);
    }

    #[tokio::test]
    async fn an_expired_refresh_token_is_invalid() {
        let f = fixture();
        let (_, tokens) = logged_in(&f).await;
        f.datastore.state.lock().unwrap().tokens[0].expires_at = Utc::now() - TimeDelta::seconds(1);

        let result = f.service.refresh(&tokens.refresh).await;

        assert_matches!(result, Err(RefreshError::InvalidRefreshToken));
        assert!(!f.datastore.token(&tokens.refresh).replaced);
    }

    #[tokio::test]
    async fn logout_revokes_the_session() {
        let f = fixture();
        let (account, tokens) = logged_in(&f).await;
        let session_id = f.datastore.token(&tokens.refresh).session_id;

        assert_ok!(f.service.logout(&tokens.refresh).await);

        assert!(f.datastore.session_revoked(&session_id));
        let ended: Vec<_> = f
            .datastore
            .audit()
            .into_iter()
            .filter(|e| e.action() == AuditAction::SessionEnded)
            .collect();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].actor(), &Actor::Account(account.id()));
        assert_matches!(
            f.service.refresh(&tokens.refresh).await,
            Err(RefreshError::InvalidRefreshToken)
        );
    }

    #[tokio::test]
    async fn logout_with_an_unknown_token_is_ok() {
        let f = fixture();

        assert_ok!(f.service.logout(&RefreshToken::generate()).await);

        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn authenticate_returns_the_active_account() {
        let f = fixture();
        let (account, tokens) = logged_in(&f).await;
        let session_id = f.datastore.token(&tokens.refresh).session_id;

        let authenticated = f
            .service
            .authenticate(tokens.access.token.as_ref())
            .await
            .unwrap();

        assert_eq!(
            authenticated,
            AuthenticatedAccount {
                account: account.clone(),
                session_id,
                publisher: None,
            }
        );
        assert_eq!(authenticated.actor(), Actor::Account(account.id()));
    }

    #[tokio::test]
    async fn authenticate_loads_the_publishers_standing() {
        let f = fixture();
        let account = Account::restore(
            AccountId::new(),
            email(),
            Role::Publisher,
            AccountStatus::Active,
        );
        f.datastore.with_account(&account, Some(PASSWORD));
        let mut profile = PublisherProfile::new(account.id(), DisplayName::new("Ada").unwrap());
        profile.review_status = ReviewStatus::Verified;
        f.datastore.with_profile(&profile);
        let tokens = f.service.login(&login_request(PASSWORD)).await.unwrap();

        let verified = f
            .service
            .authenticate(tokens.access.token.as_ref())
            .await
            .unwrap();
        // The standing is read on every request, so a suspension applies to a token already
        // issued.
        profile.review_status = ReviewStatus::Suspended;
        f.datastore.with_profile(&profile);
        let suspended = f
            .service
            .authenticate(tokens.access.token.as_ref())
            .await
            .unwrap();

        assert_eq!(
            verified.publisher,
            Some(PublisherStanding {
                review_status: ReviewStatus::Verified
            })
        );
        assert_eq!(
            suspended.publisher,
            Some(PublisherStanding {
                review_status: ReviewStatus::Suspended
            })
        );
    }

    #[tokio::test]
    async fn authenticate_refuses_a_revoked_session() {
        let f = fixture();
        let (_, tokens) = logged_in(&f).await;
        f.service.logout(&tokens.refresh).await.unwrap();

        let result = f.service.authenticate(tokens.access.token.as_ref()).await;

        assert_matches!(result, Err(AuthenticateError::Unauthenticated));
    }

    #[tokio::test]
    async fn authenticate_refuses_a_removed_account() {
        let f = fixture();
        let (account, tokens) = logged_in(&f).await;
        f.datastore
            .state
            .lock()
            .unwrap()
            .accounts
            .iter_mut()
            .for_each(|a| *a = removed(&account));

        let result = f.service.authenticate(tokens.access.token.as_ref()).await;

        assert_matches!(result, Err(AuthenticateError::Unauthenticated));
    }

    #[tokio::test]
    async fn authenticate_refuses_a_bad_token() {
        let f = fixture();

        let result = f.service.authenticate("bad").await;

        assert_matches!(result, Err(AuthenticateError::Unauthenticated));
    }

    // ---- administration ----

    const NEW_PASSWORD: &str = "a brand new passphrase";

    fn invitee() -> EmailAddress {
        EmailAddress::new("grace@example.com").unwrap()
    }

    fn caller(account: Account) -> AuthenticatedAccount {
        AuthenticatedAccount {
            account,
            session_id: SessionId::new(),
            publisher: None,
        }
    }

    fn owner_caller(f: &Fixture) -> AuthenticatedAccount {
        caller(active_owner(f))
    }

    fn admin_caller(f: &Fixture) -> AuthenticatedAccount {
        let account = Account::restore(
            AccountId::new(),
            EmailAddress::new("bob@example.com").unwrap(),
            Role::Admin,
            AccountStatus::Active,
        );
        f.datastore.with_account(&account, Some(PASSWORD));
        caller(account)
    }

    fn accept(token: &InviteToken) -> AcceptInviteRequest {
        AcceptInviteRequest::new(token.clone(), password(NEW_PASSWORD))
    }

    /// The Invite Token the last recorded message's email would carry.
    fn last_token(f: &Fixture) -> InviteToken {
        invite_token_of(&f.datastore.messages().last().unwrap().0)
    }

    #[tokio::test]
    async fn create_owner_makes_an_active_owner_with_a_cli_audit_event() {
        let f = fixture();
        let req = CreateOwnerRequest::new(email(), password(PASSWORD), "deploy".to_string());

        let account = f.service.create_owner(&req).await.unwrap();

        assert_eq!(account.role(), Role::Owner);
        assert!(account.is_active());
        assert_eq!(f.datastore.accounts(), vec![account.clone()]);
        assert_eq!(
            f.datastore.find_password_hash(&account.id()).await.unwrap(),
            Some(PasswordHash::new(format!("hash:{PASSWORD}")))
        );
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::OwnerCreated);
        assert_eq!(
            audit[0].actor(),
            &Actor::Cli {
                os_user: "deploy".to_string()
            }
        );
        assert_eq!(audit[0].resource().id(), account.id().as_uuid().to_string());
    }

    #[tokio::test]
    async fn create_owner_for_a_taken_email_is_account_exists() {
        let f = fixture();
        active_owner(&f);
        let req = CreateOwnerRequest::new(
            EmailAddress::new("ADA@example.com").unwrap(),
            password(NEW_PASSWORD),
            "deploy".to_string(),
        );

        let result = f.service.create_owner(&req).await;

        assert_matches!(result, Err(CreateOwnerError::AccountExists));
        assert_eq!(f.datastore.accounts().len(), 1);
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn reset_password_replaces_the_password_and_ends_every_session() {
        let f = fixture();
        let (account, tokens) = logged_in(&f).await;
        let req = ResetPasswordRequest::new(email(), password(NEW_PASSWORD), "deploy".to_string());

        f.service.reset_password(&req).await.unwrap();

        assert_matches!(
            f.service.authenticate(tokens.access.token.as_ref()).await,
            Err(AuthenticateError::Unauthenticated)
        );
        assert!(f.datastore.token(&tokens.refresh).revoked);
        assert_ok!(f.service.login(&login_request(NEW_PASSWORD)).await);
        assert_matches!(
            f.service.login(&login_request(PASSWORD)).await,
            Err(LoginError::InvalidCredentials)
        );
        let reset: Vec<_> = f
            .datastore
            .audit()
            .into_iter()
            .filter(|e| e.action() == AuditAction::PasswordReset)
            .collect();
        assert_eq!(reset.len(), 1);
        assert_eq!(
            reset[0].actor(),
            &Actor::Cli {
                os_user: "deploy".to_string()
            }
        );
        assert_eq!(reset[0].resource().id(), account.id().as_uuid().to_string());
    }

    #[tokio::test]
    async fn reset_password_for_an_invited_account_is_no_active_account() {
        let f = fixture();
        let owner = owner_caller(&f);
        f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let audit_before = f.datastore.audit().len();
        let req =
            ResetPasswordRequest::new(invitee(), password(NEW_PASSWORD), "deploy".to_string());

        let result = f.service.reset_password(&req).await;

        assert_matches!(result, Err(ResetPasswordError::NoActiveAccount));
        assert_eq!(f.datastore.audit().len(), audit_before);
    }

    #[tokio::test]
    async fn reset_password_for_an_unknown_email_is_no_active_account() {
        let f = fixture();
        let req = ResetPasswordRequest::new(email(), password(NEW_PASSWORD), "deploy".to_string());

        let result = f.service.reset_password(&req).await;

        assert_matches!(result, Err(ResetPasswordError::NoActiveAccount));
    }

    #[tokio::test]
    async fn an_admin_cannot_invite_resend_revoke_remove_or_list() {
        let f = fixture();
        let owner = owner_caller(&f);
        let target = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let admin = admin_caller(&f);
        let accounts = f.datastore.accounts();
        let audit = f.datastore.audit().len();
        let recorded = f.datastore.messages().len();
        let invites = f.datastore.invites_of(&target.id());

        assert_matches!(
            f.service
                .invite_admin(&admin, &EmailAddress::new("new@example.com").unwrap())
                .await,
            Err(InviteAdminError::Forbidden)
        );
        assert_matches!(
            f.service.invite_admin(&admin, &invitee()).await,
            Err(InviteAdminError::Forbidden)
        );
        assert_matches!(
            f.service.resend_invite(&admin, &target.id()).await,
            Err(InviteAdminError::Forbidden)
        );
        assert_matches!(
            f.service.resend_invite(&admin, &AccountId::new()).await,
            Err(InviteAdminError::Forbidden)
        );
        assert_matches!(
            f.service.revoke_invite(&admin, &target.id()).await,
            Err(RevokeInviteError::Forbidden)
        );
        assert_matches!(
            f.service.remove_account(&admin, &target.id()).await,
            Err(RemoveAccountError::Forbidden)
        );
        assert_matches!(
            f.service.remove_account(&admin, &AccountId::new()).await,
            Err(RemoveAccountError::Forbidden)
        );
        assert_matches!(
            f.service.list_accounts(&admin).await,
            Err(ListAccountsError::Forbidden)
        );

        assert_eq!(f.datastore.accounts(), accounts);
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(f.datastore.messages().len(), recorded);
        assert_eq!(f.datastore.invites_of(&target.id()).len(), invites.len());
        assert!(f.datastore.invites_of(&target.id())[0].is_usable(Utc::now()));
    }

    #[tokio::test]
    async fn inviting_a_new_email_creates_an_invited_admin_and_records_its_invite() {
        let f = fixture();
        let owner = owner_caller(&f);
        let before = Utc::now();

        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        let after = Utc::now();
        assert_eq!(account.role(), Role::Admin);
        assert_eq!(account.status(), AccountStatus::Invited);
        assert!(f.datastore.accounts().contains(&account));
        let messages = f.datastore.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].1,
            AccessOutbox::AdminInvite {
                account_id: account.id()
            }
        );
        let invites = f.datastore.invites_of(&account.id());
        assert_eq!(invites.len(), 1);
        assert_eq!(invites[0].token, last_token(&f));
        assert!(invites[0].expires_at >= before + TimeDelta::hours(72));
        assert!(invites[0].expires_at <= after + TimeDelta::hours(72));
        let audit = f.datastore.audit();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].action(), AuditAction::AccountInvited);
        assert_eq!(audit[0].actor(), &Actor::Account(owner.account.id()));
        assert_eq!(audit[0].resource().id(), account.id().as_uuid().to_string());
    }

    #[tokio::test]
    async fn inviting_an_invited_email_resends() {
        let f = fixture();
        let owner = owner_caller(&f);
        let first = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        let second = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        assert_eq!(second.id(), first.id());
        let messages = f.datastore.messages();
        assert_eq!(messages.len(), 2);
        assert_ne!(
            invite_token_of(&messages[0].0),
            invite_token_of(&messages[1].0)
        );
        let audit = f.datastore.audit();
        assert_eq!(audit[1].action(), AuditAction::InviteResent);
        assert_eq!(
            f.datastore
                .invites_of(&first.id())
                .iter()
                .filter(|i| i.is_usable(Utc::now()))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_concurrent_first_invite_of_the_same_email_makes_this_one_a_resend() {
        let f = fixture();
        let owner = owner_caller(&f);
        // Another Owner's first Invite of the same email commits between the lookup and the save.
        let racer = Account::invited_admin(invitee());
        f.datastore.before_next_invite_save(racer.clone());

        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        assert_eq!(account.id(), racer.id());
        let same_email: Vec<_> = f
            .datastore
            .accounts()
            .into_iter()
            .filter(|a| a.email() == &invitee())
            .collect();
        assert_eq!(same_email.len(), 1);
        assert_eq!(f.datastore.messages().len(), 1);
        assert_eq!(
            f.datastore.audit().last().unwrap().action(),
            AuditAction::InviteResent
        );
        // The racer's Invite was superseded by the one just sent.
        let invites = f.datastore.invites_of(&racer.id());
        assert_eq!(invites.len(), 2);
        assert_eq!(
            invites.iter().filter(|i| i.is_usable(Utc::now())).count(),
            1
        );
        assert_eq!(last_token(&f), invites[1].token);
    }

    #[tokio::test]
    async fn a_resend_raced_by_a_removal_does_not_undo_it() {
        let f = fixture();
        let owner = owner_caller(&f);
        let invited = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        // Another Owner's removal commits between the resend's read and its save.
        let mut removed = invited.clone();
        removed.remove();
        f.datastore.before_next_invite_save(removed);
        let audit = f.datastore.audit().len();

        let result = f.service.resend_invite(&owner, &invited.id()).await;

        assert_matches!(result, Err(InviteAdminError::NotFound));
        let stored = f.datastore.find_account(&invited.id()).await.unwrap();
        assert_eq!(stored.unwrap().status(), AccountStatus::Removed);
        assert!(
            f.datastore
                .invites_of(&invited.id())
                .iter()
                .all(|i| !i.is_usable(Utc::now()))
        );
        assert_eq!(f.datastore.audit().len(), audit);
        assert_eq!(f.datastore.messages().len(), 1);
    }

    #[tokio::test]
    async fn inviting_an_active_email_is_already_active() {
        let f = fixture();
        let owner = owner_caller(&f);
        let audit = f.datastore.audit().len();

        let result = f.service.invite_admin(&owner, &email()).await;

        assert_matches!(result, Err(InviteAdminError::AlreadyActive));
        assert!(f.datastore.messages().is_empty());
        assert_eq!(f.datastore.audit().len(), audit);
    }

    /// An Unverified Publisher Account for the invitee's address, with a Profile and a
    /// verification link that expires at `link_expires_at`, if any.
    fn unverified_sign_up(f: &Fixture, link_expires_at: Option<DateTime<Utc>>) -> Account {
        let publisher = Account::unverified_publisher(invitee());
        f.datastore.with_account(&publisher, None);
        f.datastore.with_profile(&PublisherProfile::new(
            publisher.id(),
            DisplayName::new("Grace").unwrap(),
        ));
        if let Some(expires_at) = link_expires_at {
            f.datastore
                .with_verification_link(&publisher.id(), expires_at);
        }
        publisher
    }

    #[tokio::test]
    async fn inviting_an_abandoned_sign_up_takes_the_account_over() {
        // Abandoned: its only link expired, or it has none left.
        for link in [Some(Utc::now() - TimeDelta::minutes(1)), None] {
            let f = fixture();
            let owner = owner_caller(&f);
            let publisher = unverified_sign_up(&f, link);

            let invited = f.service.invite_admin(&owner, &invitee()).await.unwrap();

            assert_eq!(invited.id(), publisher.id(), "{link:?}");
            assert_eq!(invited.role(), Role::Admin);
            assert_eq!(invited.status(), AccountStatus::Invited);
            let stored = f
                .datastore
                .find_account(&publisher.id())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored, invited);
            assert_none!(
                f.datastore
                    .find_publisher_profile(&publisher.id())
                    .await
                    .unwrap()
            );
            assert!(!f.datastore.has_live_verification_link(&publisher.id()));
            let invites = f.datastore.invites_of(&publisher.id());
            assert_eq!(invites.len(), 1);
            let messages = f.datastore.messages();
            assert_eq!(
                messages.iter().map(|m| m.1.clone()).collect::<Vec<_>>(),
                vec![AccessOutbox::AdminInvite {
                    account_id: publisher.id()
                }]
            );
            assert_eq!(invites[0].id.as_uuid(), messages[0].0.as_uuid());
            assert_eq!(invites[0].token, invite_token_of(&messages[0].0));
            let audit = f.datastore.audit();
            let event = audit.last().unwrap();
            assert_eq!(event.action(), AuditAction::AccountInvited);
            assert_eq!(event.actor(), &owner.actor());
            assert_eq!(
                event.details().get("took_over").map(String::as_str),
                Some("abandoned_publisher_sign_up")
            );
        }
    }

    #[tokio::test]
    async fn inviting_an_address_whose_sign_up_link_is_live_is_refused() {
        let f = fixture();
        let owner = owner_caller(&f);
        let publisher = unverified_sign_up(&f, Some(Utc::now() + TimeDelta::hours(1)));
        let audit = f.datastore.audit().len();

        let result = f.service.invite_admin(&owner, &invitee()).await;

        assert_matches!(result, Err(InviteAdminError::SignUpPending));
        assert_eq!(
            result.unwrap_err().to_string(),
            "this address has a pending publisher sign-up; try again after its link expires"
        );
        let stored = f
            .datastore
            .find_account(&publisher.id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored, publisher);
        assert_some!(
            f.datastore
                .find_publisher_profile(&publisher.id())
                .await
                .unwrap()
        );
        assert!(f.datastore.has_live_verification_link(&publisher.id()));
        assert!(f.datastore.invites_of(&publisher.id()).is_empty());
        assert!(f.datastore.messages().is_empty());
        assert_eq!(f.datastore.audit().len(), audit);
    }

    /// A resend that commits between the invite's lookup and its write leaves a live link, so
    /// the takeover is refused rather than leaving that link on an Admin Account.
    #[tokio::test]
    async fn a_resend_racing_a_takeover_refuses_the_takeover() {
        let f = fixture();
        let owner = owner_caller(&f);
        let publisher = unverified_sign_up(&f, None);
        f.datastore
            .before_next_takeover_resend(&publisher.id(), Utc::now() + TimeDelta::hours(1));

        let result = f.service.invite_admin(&owner, &invitee()).await;

        assert_matches!(result, Err(InviteAdminError::SignUpPending));
        let stored = f
            .datastore
            .find_account(&publisher.id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.role(), Role::Publisher);
        assert!(f.datastore.messages().is_empty());
    }

    #[tokio::test]
    async fn inviting_a_publisher_is_refused_and_changes_nothing() {
        // An Invite must never turn a Publisher into an Admin once their address is theirs:
        // verified (Active) or Removed. An Unverified one is covered by the takeover tests.
        for status in [AccountStatus::Removed, AccountStatus::Active] {
            let f = fixture();
            let owner = owner_caller(&f);
            let publisher = Account::restore(AccountId::new(), invitee(), Role::Publisher, status);
            f.datastore.with_account(&publisher, None);
            let audit = f.datastore.audit().len();

            let result = f.service.invite_admin(&owner, &invitee()).await;

            assert_matches!(result, Err(InviteAdminError::IsPublisher), "{status:?}");
            assert_eq!(
                result.unwrap_err().to_string(),
                "this address belongs to a publisher account and cannot be invited as an admin"
            );
            let stored = f
                .datastore
                .find_account(&publisher.id())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored.role(), Role::Publisher, "{status:?}");
            assert_eq!(stored.status(), status, "{status:?}");
            assert!(f.datastore.invites_of(&publisher.id()).is_empty());
            assert!(f.datastore.messages().is_empty());
            assert_eq!(f.datastore.audit().len(), audit, "{status:?}");
        }
    }

    #[tokio::test]
    async fn inviting_a_removed_email_reinvites_the_same_account() {
        let f = fixture();
        let owner = owner_caller(&f);
        let first = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        f.service.remove_account(&owner, &first.id()).await.unwrap();

        let again = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        assert_eq!(again.id(), first.id());
        assert_eq!(again.status(), AccountStatus::Invited);
        assert_eq!(f.datastore.accounts().len(), 2);
        assert_eq!(f.datastore.messages().len(), 2);
        assert_eq!(
            f.datastore.audit().last().unwrap().action(),
            AuditAction::AccountInvited
        );
        assert_ok!(f.service.accept_invite(&accept(&last_token(&f))).await);
    }

    #[tokio::test]
    async fn inviting_a_removed_owner_reinvites_them_as_an_admin() {
        let f = fixture();
        let owner = owner_caller(&f);
        let removed_owner = Account::restore(
            AccountId::new(),
            invitee(),
            Role::Owner,
            AccountStatus::Removed,
        );
        f.datastore.with_account(&removed_owner, None);

        let again = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        assert_eq!(again.id(), removed_owner.id());
        assert_eq!(again.status(), AccountStatus::Invited);
        assert_eq!(again.role(), Role::Admin);
        f.service
            .accept_invite(&accept(&last_token(&f)))
            .await
            .unwrap();
        let stored = f
            .datastore
            .find_account(&removed_owner.id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.status(), AccountStatus::Active);
        assert_eq!(stored.role(), Role::Admin);
    }

    #[tokio::test]
    async fn resending_supersedes_the_first_token() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let first = last_token(&f);

        f.service
            .resend_invite(&owner, &account.id())
            .await
            .unwrap();
        let second = last_token(&f);

        assert_ne!(first, second);
        assert_matches!(
            f.service.accept_invite(&accept(&first)).await,
            Err(AcceptInviteError::InvalidInvite)
        );
        assert_ok!(f.service.accept_invite(&accept(&second)).await);
        let actions: Vec<_> = f.datastore.audit().iter().map(|e| e.action()).collect();
        assert_eq!(
            actions,
            [
                AuditAction::AccountInvited,
                AuditAction::InviteResent,
                AuditAction::AccountActivated
            ]
        );
    }

    #[tokio::test]
    async fn resending_for_an_unknown_removed_or_active_account() {
        let f = fixture();
        let owner = owner_caller(&f);
        let target = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        f.service
            .remove_account(&owner, &target.id())
            .await
            .unwrap();

        assert_matches!(
            f.service.resend_invite(&owner, &AccountId::new()).await,
            Err(InviteAdminError::NotFound)
        );
        assert_matches!(
            f.service.resend_invite(&owner, &target.id()).await,
            Err(InviteAdminError::NotFound)
        );
        assert_matches!(
            f.service.resend_invite(&owner, &owner.account.id()).await,
            Err(InviteAdminError::AlreadyActive)
        );
        assert_eq!(f.datastore.messages().len(), 1);
    }

    #[tokio::test]
    async fn revoking_leaves_the_account_invited_with_no_usable_invite() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let token = last_token(&f);

        f.service
            .revoke_invite(&owner, &account.id())
            .await
            .unwrap();

        let stored = f.datastore.find_account(&account.id()).await.unwrap();
        assert_eq!(stored.unwrap().status(), AccountStatus::Invited);
        assert!(
            f.datastore
                .invites_of(&account.id())
                .iter()
                .all(|i| !i.is_usable(Utc::now()))
        );
        assert_matches!(
            f.service.accept_invite(&accept(&token)).await,
            Err(AcceptInviteError::InvalidInvite)
        );
        let last = f.datastore.audit().pop().unwrap();
        assert_eq!(last.action(), AuditAction::InviteRevoked);
        assert_eq!(last.actor(), &Actor::Account(owner.account.id()));
    }

    #[tokio::test]
    async fn revoking_for_an_unknown_or_active_account_is_not_found() {
        let f = fixture();
        let owner = owner_caller(&f);

        assert_matches!(
            f.service.revoke_invite(&owner, &AccountId::new()).await,
            Err(RevokeInviteError::NotFound)
        );
        assert_matches!(
            f.service.revoke_invite(&owner, &owner.account.id()).await,
            Err(RevokeInviteError::NotFound)
        );
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn accepting_activates_the_account_and_sets_the_password() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let token = last_token(&f);

        f.service.accept_invite(&accept(&token)).await.unwrap();

        let stored = f
            .datastore
            .find_account(&account.id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.status(), AccountStatus::Active);
        let audit = f.datastore.audit().pop().unwrap();
        assert_eq!(audit.action(), AuditAction::AccountActivated);
        assert_eq!(audit.actor(), &Actor::Account(account.id()));
        assert_eq!(audit.resource().id(), account.id().as_uuid().to_string());
        assert_matches!(
            f.service.accept_invite(&accept(&token)).await,
            Err(AcceptInviteError::InvalidInvite)
        );
        let login = LoginRequest::new(invitee(), password(NEW_PASSWORD));
        assert_ok!(f.service.login(&login).await);
    }

    #[tokio::test]
    async fn an_expired_invite_is_invalid() {
        let f = fixture();
        let owner = owner_caller(&f);
        f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let token = last_token(&f);
        f.datastore.expire_invites();

        let result = f.service.accept_invite(&accept(&token)).await;

        assert_matches!(result, Err(AcceptInviteError::InvalidInvite));
    }

    #[tokio::test]
    async fn an_unknown_invite_is_invalid() {
        let f = fixture();

        let result = f
            .service
            .accept_invite(&accept(&InviteToken::generate()))
            .await;

        assert_matches!(result, Err(AcceptInviteError::InvalidInvite));
    }

    #[tokio::test]
    async fn the_store_refuses_an_expired_invite_and_keeps_used_ones_unrevoked() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let invite = f.datastore.invites_of(&account.id())[0].id;
        let mut active = account.clone();
        active.activate().unwrap();
        let hash = PasswordHash::new("hash:x".to_string());
        let event = AuditEvent::now(
            Actor::Account(account.id()),
            AuditAction::AccountActivated,
            crate::domain::audit::Resource::account(&account.id()),
        );

        f.datastore.expire_invites();
        let expired = f
            .datastore
            .accept_invite(invite, &active, &hash, &event)
            .await;
        assert_matches!(expired, Err(AcceptInviteStoreError::NoLongerUsable));

        // A used Invite is not rewritten as revoked by a later revoke.
        let g = fixture();
        let owner = owner_caller(&g);
        let account = g.service.invite_admin(&owner, &invitee()).await.unwrap();
        g.service
            .accept_invite(&accept(&last_token(&g)))
            .await
            .unwrap();
        g.service
            .remove_account(&owner, &account.id())
            .await
            .unwrap();
        let invites = g.datastore.invites_of(&account.id());
        assert!(invites[0].used && !invites[0].revoked);
    }

    #[tokio::test]
    async fn removing_an_admin_revokes_their_sessions_and_invites() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        f.service
            .accept_invite(&accept(&last_token(&f)))
            .await
            .unwrap();
        let login = LoginRequest::new(invitee(), password(NEW_PASSWORD));
        let tokens = f.service.login(&login).await.unwrap();
        assert_ok!(f.service.authenticate(tokens.access.token.as_ref()).await);

        f.service
            .remove_account(&owner, &account.id())
            .await
            .unwrap();

        assert_matches!(
            f.service.authenticate(tokens.access.token.as_ref()).await,
            Err(AuthenticateError::Unauthenticated)
        );
        let stored = f
            .datastore
            .find_account(&account.id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.status(), AccountStatus::Removed);
        let last = f.datastore.audit().pop().unwrap();
        assert_eq!(last.action(), AuditAction::AccountRemoved);
        assert_eq!(last.actor(), &Actor::Account(owner.account.id()));
    }

    #[tokio::test]
    async fn removing_a_publisher_unpublishes_their_newsletters() {
        let f = fixture();
        let owner = owner_caller(&f);
        let publisher = Account::restore(
            AccountId::new(),
            invitee(),
            Role::Publisher,
            AccountStatus::Active,
        );
        f.datastore.with_account(&publisher, Some(PASSWORD));
        let published = NewsletterId::new();
        let draft = NewsletterId::new();
        let someone_elses = NewsletterId::new();
        f.datastore
            .with_newsletter(published, publisher.id(), NewsletterStatus::Published);
        f.datastore
            .with_newsletter(draft, publisher.id(), NewsletterStatus::Draft);
        f.datastore.with_newsletter(
            someone_elses,
            owner.account.id(),
            NewsletterStatus::Published,
        );

        f.service
            .remove_account(&owner, &publisher.id())
            .await
            .unwrap();

        assert_eq!(
            f.datastore.newsletter_status(published),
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
        let audit = f.datastore.audit();
        let actions: Vec<_> = audit.iter().map(AuditEvent::action).collect();
        assert_eq!(
            actions,
            vec![
                AuditAction::AccountRemoved,
                AuditAction::NewsletterUnpublished
            ]
        );
        let unpublished = &audit[1];
        assert_eq!(unpublished.actor(), &Actor::Account(owner.account.id()));
        assert_eq!(unpublished.resource().id(), published.as_uuid().to_string());
        assert_eq!(
            unpublished.details().get("reason").map(String::as_str),
            Some("owner_removed")
        );
    }

    #[tokio::test]
    async fn removing_an_invited_admin_revokes_the_invite() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let token = last_token(&f);

        f.service
            .remove_account(&owner, &account.id())
            .await
            .unwrap();

        assert_matches!(
            f.service.accept_invite(&accept(&token)).await,
            Err(AcceptInviteError::InvalidInvite)
        );
    }

    #[tokio::test]
    async fn removing_an_unknown_account_is_not_found() {
        let f = fixture();
        let owner = owner_caller(&f);

        let result = f.service.remove_account(&owner, &AccountId::new()).await;

        assert_matches!(result, Err(RemoveAccountError::NotFound));
    }

    #[tokio::test]
    async fn the_last_owner_cannot_be_removed() {
        let f = fixture();
        let owner = owner_caller(&f);

        let result = f.service.remove_account(&owner, &owner.account.id()).await;

        assert_matches!(result, Err(RemoveAccountError::LastOwner));
        assert!(f.datastore.accounts()[0].is_active());
        assert!(f.datastore.audit().is_empty());
    }

    #[tokio::test]
    async fn an_owner_can_be_removed_while_another_remains() {
        let f = fixture();
        let owner = owner_caller(&f);
        let second = Account::owner(EmailAddress::new("second@example.com").unwrap());
        f.datastore.with_account(&second, Some(PASSWORD));

        let result = f.service.remove_account(&owner, &second.id()).await;

        assert_ok!(result);
    }

    #[tokio::test]
    async fn an_owner_lists_every_account() {
        let f = fixture();
        let owner = owner_caller(&f);
        f.service.invite_admin(&owner, &invitee()).await.unwrap();

        let accounts = f.service.list_accounts(&owner).await.unwrap();

        assert_eq!(accounts.len(), 2);
    }

    #[tokio::test]
    async fn an_invite_records_one_admin_invite_message_whose_token_derives_from_it() {
        let f = fixture();
        let owner = owner_caller(&f);

        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        let messages = f.datastore.messages();
        assert_eq!(messages.len(), 1);
        let (id, payload) = &messages[0];
        assert_eq!(payload.kind(), OutboxKind::AdminInvite);
        assert_eq!(payload.subject_id(), account.id().as_uuid());
        // The Invite is stored under the message id, with the token derived from that id.
        let invites = f.datastore.invites_of(&account.id());
        assert_eq!(invites.len(), 1);
        assert_eq!(invites[0].id.as_uuid(), id.as_uuid());
        assert_eq!(invites[0].token, invite_token_of(id));
        // Nothing needs the email to have gone out for the Invite to be accepted.
        assert_ok!(f.service.accept_invite(&accept(&invite_token_of(id))).await);
    }

    #[tokio::test]
    async fn every_invite_of_one_account_records_its_own_message() {
        let f = fixture();
        let owner = owner_caller(&f);
        let account = f.service.invite_admin(&owner, &invitee()).await.unwrap();

        f.service
            .resend_invite(&owner, &account.id())
            .await
            .unwrap();

        let messages = f.datastore.messages();
        assert_eq!(messages.len(), 2);
        assert_ne!(messages[0].0, messages[1].0);
        let invites = f.datastore.invites_of(&account.id());
        assert_eq!(
            invites.iter().map(|i| i.id.as_uuid()).collect::<Vec<_>>(),
            messages.iter().map(|m| m.0.as_uuid()).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn a_refused_invite_records_nothing() {
        // EmailTaken and StatusChanged: a racer commits first, and the retry decides again.
        let f = fixture();
        let owner = owner_caller(&f);
        let racer = Account::invited_admin(invitee());
        f.datastore.before_next_invite_save(racer.clone());
        f.service.invite_admin(&owner, &invitee()).await.unwrap();
        // The racer stored its own Invite directly, so only the retry recorded a message.
        assert_eq!(f.datastore.messages().len(), 1);

        // StatusChanged on a resend: the Account was removed after the read.
        let f = fixture();
        let owner = owner_caller(&f);
        let invited = f.service.invite_admin(&owner, &invitee()).await.unwrap();
        let mut removed = invited.clone();
        removed.remove();
        f.datastore.before_next_invite_save(removed);
        assert_matches!(
            f.service.resend_invite(&owner, &invited.id()).await,
            Err(InviteAdminError::NotFound)
        );
        assert_eq!(f.datastore.messages().len(), 1);

        // SignUpPending on a takeover: a live verification link.
        let f = fixture();
        let owner = owner_caller(&f);
        unverified_sign_up(&f, Some(Utc::now() + TimeDelta::hours(1)));
        assert_matches!(
            f.service.invite_admin(&owner, &invitee()).await,
            Err(InviteAdminError::SignUpPending)
        );
        assert!(f.datastore.messages().is_empty());

        // An Account that cannot be invited at all.
        let f = fixture();
        let owner = owner_caller(&f);
        assert_matches!(
            f.service.invite_admin(&owner, &email()).await,
            Err(InviteAdminError::AlreadyActive)
        );
        assert!(f.datastore.messages().is_empty());
    }
}
