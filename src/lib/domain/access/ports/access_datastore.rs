use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
use crate::domain::access::values::{AccountStatus, InviteToken, PasswordHash, RefreshToken};
use crate::domain::audit::AuditEvent;
use crate::domain::shared::ids::AccountId;
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// A Refresh Token as stored, found by the token itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRefreshToken {
    pub session_id: SessionId,
    pub account_id: AccountId,
    pub expires_at: DateTime<Utc>,
    /// A newer Refresh Token took its place in the Session.
    pub replaced: bool,
    /// The Session it belongs to was revoked.
    pub revoked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateOutcome {
    Rotated,
    /// The old Refresh Token was already replaced or revoked, so nothing changed.
    NotCurrent,
}

#[derive(Debug, Error)]
pub enum InsertOwnerError {
    #[error("an account with this email address already exists")]
    EmailTaken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum SaveInviteError {
    /// Another Account has the Email Address: a concurrent first Invite of it stored its own
    /// Account first.
    #[error("an account with this email address already exists")]
    EmailTaken,

    /// The Account is no longer in the Account Status the caller read: a concurrent removal,
    /// acceptance or Invite changed it first.
    #[error("the account changed while it was being invited")]
    StatusChanged,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum AcceptInviteStoreError {
    /// The Invite was used, revoked or expired by the time of the write.
    #[error("the invite is no longer usable")]
    NoLongerUsable,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum StartSessionError {
    /// By the time of the write the Account was no longer Active, or its password was no longer
    /// the one the login verified.
    #[error("the login is no longer valid")]
    NoLongerValid,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RemoveAccountStoreError {
    /// No other Active Owner would remain.
    #[error("the last active owner cannot be removed")]
    LastOwner,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// `AccessDatastorePort` represents a store of Accounts, their Password Credentials, Invites,
/// Sessions, Refresh Tokens and login attempts.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
///
/// Every write that takes an [AuditEvent] stores it in the same transaction as the change, and
/// tags that transaction with the event's Actor, so a change is never stored without its Audit
/// Event.
pub trait AccessDatastorePort: Send + Sync + Clone + 'static {
    /// Asynchronously find the Account with `email`, if any. Email Addresses match regardless of
    /// letter case.
    fn find_account_by_email(
        &self,
        email: &EmailAddress,
    ) -> impl Future<Output = Result<Option<Account>, anyhow::Error>> + Send;

    fn find_account(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<Option<Account>, anyhow::Error>> + Send;

    /// The Account's current password hash, if it has a Password Credential.
    fn find_password_hash(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<Option<PasswordHash>, anyhow::Error>> + Send;

    fn list_accounts(&self) -> impl Future<Output = Result<Vec<Account>, anyhow::Error>> + Send;

    /// Store a new Active Owner with its password hash.
    ///
    /// # Errors
    ///
    /// - [InsertOwnerError::EmailTaken] if an Account has the Email Address.
    fn insert_owner(
        &self,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), InsertOwnerError>> + Send;

    /// Store `account` (Invited) if new or update it, revoke its usable Invites and store a new
    /// one that expires at `expires_at`.
    ///
    /// `read_status` is the Account Status the caller read before deciding to invite: `None` for
    /// an Account it found no row for. The caller read it outside this write, so the write MUST
    /// lock the Account's row and check, atomically with writing, that it is unchanged.
    ///
    /// # Errors
    ///
    /// - [SaveInviteError::EmailTaken] if `account` is new and another Account has its Email
    ///   Address. Nothing is stored.
    /// - [SaveInviteError::StatusChanged] if the stored Account Status is not `read_status` (for
    ///   example a resend raced by a removal). Nothing is stored.
    fn save_invite(
        &self,
        account: &Account,
        read_status: Option<AccountStatus>,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), SaveInviteError>> + Send;

    /// Revoke the usable Invites of the Account.
    fn revoke_invites(
        &self,
        id: &AccountId,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// The Invite that `token` names, and its Account, if it is neither used, revoked nor
    /// expired as of `now`.
    fn find_usable_invite(
        &self,
        token: &InviteToken,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<(InviteId, Account)>, anyhow::Error>> + Send;

    /// Mark the Invite used, store the password Credential, store the Account (Active) and revoke
    /// any Session it still has from before. The Invite MUST be marked used only if it is still
    /// usable, atomically with the rest.
    ///
    /// # Errors
    ///
    /// - [AcceptInviteStoreError::NoLongerUsable] if it is not.
    fn accept_invite(
        &self,
        invite: InviteId,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), AcceptInviteStoreError>> + Send;

    /// Store `account` (Removed) and revoke its Sessions and Invites. MUST lock all Active Owner
    /// rows and refuse if no other Active Owner would remain. MUST also lock the Account so that
    /// it excludes a concurrent [Self::start_session]: a Session is either started before the
    /// removal, and revoked by it, or refused after it.
    ///
    /// # Errors
    ///
    /// - [RemoveAccountStoreError::LastOwner] if it would remove the last Active Owner.
    fn remove_account(
        &self,
        account: &Account,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), RemoveAccountStoreError>> + Send;

    /// Replace the Account's password Credential and revoke every one of its Sessions. MUST lock
    /// the Account so that it excludes a concurrent [Self::start_session], as
    /// [Self::remove_account] does.
    fn set_password(
        &self,
        id: &AccountId,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Record a login attempt for `email` (matched regardless of letter case, as in
    /// [Self::find_account_by_email]) at `at`, and forget attempts before `prune_before`.
    ///
    /// The attempt is stored as a failure, and stays one until
    /// [Self::mark_login_attempt_succeeded], so an attempt whose password is still being checked
    /// already counts toward the login limit.
    fn record_login_attempt(
        &self,
        email: &EmailAddress,
        at: DateTime<Utc>,
        prune_before: DateTime<Utc>,
    ) -> impl Future<Output = Result<LoginAttemptId, anyhow::Error>> + Send;

    /// Mark a recorded login attempt as succeeded, so it no longer counts as a failure.
    fn mark_login_attempt_succeeded(
        &self,
        id: &LoginAttemptId,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// When `email` (matched regardless of letter case, as in [Self::find_account_by_email])
    /// failed to log in since `since`, oldest first.
    fn find_login_failures(
        &self,
        email: &EmailAddress,
        since: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<DateTime<Utc>>, anyhow::Error>> + Send;

    /// Store a new Session for the Account, with its first Refresh Token, for a login that
    /// verified the password against `verified`.
    ///
    /// MUST, in the same transaction and under locks that [Self::set_password] and
    /// [Self::remove_account] wait for, check that the Account is still Active and that its
    /// password hash is still `verified`, and write nothing otherwise. So a Session never starts
    /// after a password reset or a removal that the login raced with.
    ///
    /// # Errors
    ///
    /// - [StartSessionError::NoLongerValid] if the Account is no longer Active or its password
    ///   changed.
    fn start_session(
        &self,
        account_id: &AccountId,
        verified: &PasswordHash,
        session_id: &SessionId,
        refresh_token: &RefreshToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), StartSessionError>> + Send;

    fn find_refresh_token(
        &self,
        token: &RefreshToken,
    ) -> impl Future<Output = Result<Option<StoredRefreshToken>, anyhow::Error>> + Send;

    /// Mark `old` replaced and store `new` in its Session, expiring at `expires_at`. MUST be
    /// atomic: if `old` was already replaced or revoked by the time of the write, nothing changes
    /// and the outcome is [RotateOutcome::NotCurrent].
    fn rotate_refresh_token(
        &self,
        old: &RefreshToken,
        new: &RefreshToken,
        expires_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<RotateOutcome, anyhow::Error>> + Send;

    /// Revoke the Session and its Refresh Tokens.
    fn revoke_session(
        &self,
        id: &SessionId,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// The Account of the Session, when the Session is not revoked.
    fn find_live_session_account(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<Account>, anyhow::Error>> + Send;
}
