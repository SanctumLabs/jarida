use crate::domain::access::entities::account::Account;
use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
use crate::domain::access::entities::publisher_profile::PublisherProfile;
use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::dto::admin::ListedAccount;
use crate::domain::access::ports::dto::publisher::PublisherDetail;
use crate::domain::access::values::{
    AccountStatus, InviteToken, PasswordHash, RefreshToken, ReviewStatus, VerificationToken,
};
use crate::domain::audit::{AuditAction, AuditEvent, Resource};
use crate::domain::newsletter::ports::dto::newsletter::Page;
use crate::domain::outbox::values::outbox_message::OutboxMessage;
use crate::domain::shared::ids::{AccountId, NewsletterId};
use crate::domain::shared::values::email::EmailAddress;
use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;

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

/// A Verification Token as stored, found by the token itself, that is neither used nor replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredVerification {
    pub account: Account,
    pub expires_at: DateTime<Utc>,
}

/// Whether a verification request is within the rate limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    /// It was recorded, and may be acted on.
    Allowed,
    /// The address is over the limit; nothing was recorded.
    Limited,
}

/// Where an Invite stands at send time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteState {
    /// Neither used, revoked nor expired.
    Usable,
    /// Revoked, for example by a resend, a removal or a takeover.
    Revoked,
    /// Used: the invited person accepted it.
    Accepted,
    Expired,
}

/// What the outbox needs to know about an Invite before it sends the email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteDelivery {
    /// Where the Invite goes: the Email Address of its Account.
    pub email: EmailAddress,
    pub state: InviteState,
    /// The stored digest is the digest of the token the caller derived.
    pub token_matches: bool,
}

/// Where a Verification Token stands at send time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationState {
    /// Neither used, replaced nor expired.
    Usable,
    /// Used: the Publisher verified their Email Address with it.
    Used,
    /// A newer Verification Token exists for the Account (a resend replaced this one).
    Replaced,
    Expired,
}

/// What the outbox needs to know about a Verification Token before it sends the email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationDelivery {
    /// The Account the token belongs to; its Email Address is where the email goes.
    pub account: Account,
    pub state: VerificationState,
    /// The stored digest is the digest of the token the caller derived.
    pub token_matches: bool,
}

#[derive(Debug, Error)]
pub enum InsertPublisherError {
    /// Another Account has the Email Address: a concurrent sign-up stored its own Account first.
    #[error("an account with this email address already exists")]
    EmailTaken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ConsumeVerificationError {
    /// The Account was no longer Unverified at the time of the write (a concurrent use of its
    /// token verified it first), or the token was used or replaced after it was looked up.
    #[error("the verification was already used")]
    AlreadyUsed,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum InsertOwnerError {
    #[error("an account with this email address already exists")]
    EmailTaken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum TakeOverSignUpError {
    /// The Account still has a live Verification Token: one neither used nor replaced, that
    /// expires after `now`. The sign-up is not abandoned.
    #[error("the publisher sign-up still has a live verification link")]
    SignUpPending,

    /// The Account is no longer an Unverified Publisher: a concurrent verification or Invite
    /// changed it first.
    #[error("the account changed while it was being taken over")]
    StatusChanged,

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

#[derive(Debug, Error)]
pub enum SaveProfileError {
    /// The stored Profile is no longer the version the caller read: a concurrent edit or review
    /// action stored it first. Nothing is stored.
    #[error("the publisher profile changed while it was being saved")]
    Changed,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

/// Why a write unpublished a Publisher's Newsletters along with its own change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpublishCause {
    /// An Admin suspended the Publisher.
    Suspended,
    /// An Owner removed the Publisher's Account.
    OwnerRemoved,
}

impl UnpublishCause {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnpublishCause::Suspended => "suspended",
            UnpublishCause::OwnerRemoved => "owner_removed",
        }
    }

    /// The `newsletter.unpublished` Audit Event for `newsletter`, unpublished by the write that
    /// `cause` records: the same Actor and time, with detail `reason`.
    pub fn event(&self, cause: &AuditEvent, newsletter: &NewsletterId) -> AuditEvent {
        AuditEvent::at(
            cause.occurred_at(),
            cause.actor().clone(),
            AuditAction::NewsletterUnpublished,
            Resource::newsletter(newsletter),
        )
        .with_detail("reason", self.as_str())
    }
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

    /// Every Account, with where the email of its current Invite stands.
    fn list_accounts(
        &self,
    ) -> impl Future<Output = Result<Vec<ListedAccount>, anyhow::Error>> + Send;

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
    /// one that expires at `expires_at`, and record `message`, the outbox message that owes the
    /// Invite's email, in the same transaction.
    ///
    /// The new Invite's id MUST be `message.id()`, and `token`, the token derived from that id,
    /// is stored only as a digest.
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
    #[allow(clippy::too_many_arguments)]
    fn save_invite(
        &self,
        account: &Account,
        read_status: Option<AccountStatus>,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> impl Future<Output = Result<(), SaveInviteError>> + Send;

    /// Take over the abandoned sign-up of `account`, which the caller read as an Unverified
    /// Publisher and turned into an Invited Admin, in one transaction: store `account`, delete
    /// its Publisher Profile, mark its remaining Verification Tokens replaced, store a new Invite
    /// that expires at `expires_at` (its id `message.id()`, as in [`Self::save_invite`]), record
    /// `message` in the outbox, and store `event`.
    ///
    /// The Account's row MUST be locked first, as a resend and a verification lock it, so neither
    /// can commit a live token or an activation between the check and the takeover. An
    /// Unverified Account can never log in, so it owns no Newsletters; the write MUST refuse
    /// (with an error) rather than delete a Profile whose Account owns any.
    ///
    /// # Errors
    ///
    /// - [TakeOverSignUpError::StatusChanged] if the stored Account is no longer an Unverified
    ///   Publisher. Nothing is stored.
    /// - [TakeOverSignUpError::SignUpPending] if it has a Verification Token that is neither used
    ///   nor replaced and expires after `now`. Nothing is stored.
    #[allow(clippy::too_many_arguments)]
    fn take_over_abandoned_sign_up(
        &self,
        account: &Account,
        token: &InviteToken,
        invited_by: &AccountId,
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> impl Future<Output = Result<(), TakeOverSignUpError>> + Send;

    /// Revoke the usable Invites of the Account.
    fn revoke_invites(
        &self,
        id: &AccountId,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// The Invite whose row id is `id`, which is the id of the outbox message that carries it,
    /// if there is one. `token_matches` says whether the stored digest is the digest of `token`;
    /// when it is not, the token key changed while the message waited.
    ///
    /// An Invite that a resend replaced is found and reported [InviteState::Revoked].
    fn find_invite_for_delivery(
        &self,
        id: Uuid,
        token: &InviteToken,
    ) -> impl Future<Output = Result<Option<InviteDelivery>, anyhow::Error>> + Send;

    /// The Verification Token whose row id is `id`, which is the id of the outbox message that
    /// carries it, with its Account, if there is one. `token_matches` says whether the stored
    /// digest is the digest of `token`; when it is not, the token key changed while the message
    /// waited.
    ///
    /// A token that a resend replaced, or that was used, is found and reported as such.
    fn find_verification_for_delivery(
        &self,
        id: Uuid,
        token: &VerificationToken,
    ) -> impl Future<Output = Result<Option<VerificationDelivery>, anyhow::Error>> + Send;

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
    /// For a Publisher, MUST also, in the same transaction and under the locks
    /// [Self::suspend_publisher] takes, unpublish every Published Newsletter the Account owns,
    /// keeping their Subscribers, and store after `event` one
    /// [UnpublishCause::OwnerRemoved] event per Newsletter ([UnpublishCause::event]).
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

    /// Store a new Unverified Publisher: its Account (with no Credential) and Publisher Profile,
    /// and its first Verification Token, expiring at `expires_at`, in one transaction.
    ///
    /// With a `message` (the email that carries the token is owed), the token is stored under
    /// `message.id()` and `message` is recorded in the outbox in the same transaction, so the
    /// relay finds the token by the message id. Without one (the address asked for too many
    /// links), the token is stored under an id of its own and no email is recorded.
    ///
    /// # Errors
    ///
    /// - [InsertPublisherError::EmailTaken] if an Account has the Email Address. Nothing is
    ///   stored, the message included.
    fn insert_publisher(
        &self,
        account: &Account,
        profile: &PublisherProfile,
        token: &VerificationToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: Option<&OutboxMessage<AccessOutbox>>,
    ) -> impl Future<Output = Result<(), InsertPublisherError>> + Send;

    /// The Verification Token that `token` names, and its Account, if the token is neither used
    /// nor replaced. It may have expired: the caller compares `expires_at` with the time.
    fn find_verification(
        &self,
        token: &VerificationToken,
    ) -> impl Future<Output = Result<Option<StoredVerification>, anyhow::Error>> + Send;

    /// Store `account` (Active) and its password Credential `hash` (the Account has none yet),
    /// and mark its Verification Tokens used. MUST do so only if the stored Account is still
    /// Unverified and `token`, the one the caller found with [Self::find_verification], is still
    /// neither used nor replaced, both checked under lock atomically with the writes.
    ///
    /// The token is re-checked because a resend that commits after the lookup replaces it: the
    /// newest link is then the only one that verifies, as the Publisher was told by the resend.
    ///
    /// # Errors
    ///
    /// - [ConsumeVerificationError::AlreadyUsed] if the Account is no longer Unverified, or
    ///   `token` was used or replaced since the lookup. Nothing is stored then.
    fn consume_verification(
        &self,
        token: &VerificationToken,
        account: &Account,
        hash: &PasswordHash,
        event: &AuditEvent,
    ) -> impl Future<Output = Result<(), ConsumeVerificationError>> + Send;

    /// Record a verification request, a sign-up or a resend, for the Email Address (matched
    /// regardless of letter case, as in [Self::find_account_by_email]) at `now`, if the address
    /// made fewer than `max` recorded requests since `period_start`; otherwise record nothing.
    /// "Since" includes `period_start` itself, as in [Self::find_login_failures]: a request at
    /// exactly `period_start` counts, and only those strictly before it are outside the period.
    ///
    /// Every request counts, whatever the state of the address's Account, or whether it has
    /// one. MUST be atomic: counting and recording happen in one step, serialised per address,
    /// so concurrent requests cannot burst past `max`. Requests before `period_start` may be
    /// forgotten. This is a rate-limit log, not an audit trail: it gets no [AuditEvent].
    fn record_verification_request(
        &self,
        email: &EmailAddress,
        now: DateTime<Utc>,
        period_start: DateTime<Utc>,
        max: usize,
    ) -> impl Future<Output = Result<RequestOutcome, anyhow::Error>> + Send;

    /// Delete every recorded verification request from strictly before `before`, and say how
    /// many were deleted. Requests that old no longer count towards any limit, and keeping them
    /// would let the log grow without bound.
    fn delete_verification_requests_before(
        &self,
        before: DateTime<Utc>,
    ) -> impl Future<Output = Result<u64, anyhow::Error>> + Send;

    /// Replace the Unverified Account's usable Verification Tokens with `token`, expiring at
    /// `expires_at` and stored under `message.id()`, record `message` in the outbox, and store
    /// `event`, in one transaction. MUST do nothing, and store neither the event nor the message,
    /// if the Account is no longer Unverified.
    fn replace_verification_token(
        &self,
        id: &AccountId,
        token: &VerificationToken,
        expires_at: DateTime<Utc>,
        event: &AuditEvent,
        message: &OutboxMessage<AccessOutbox>,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// Record `message` in the outbox, on its own: the email of a change that stores nothing
    /// else, such as telling an existing Account that someone tried to sign up with its address.
    fn enqueue_access_message(
        &self,
        message: &OutboxMessage<AccessOutbox>,
    ) -> impl Future<Output = Result<(), anyhow::Error>> + Send;

    /// The Publisher Profile of the Account, if it has one.
    fn find_publisher_profile(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<Option<PublisherProfile>, anyhow::Error>> + Send;

    /// The Publisher, as an Admin sees them, if the Account has a Publisher Profile, is still a
    /// Publisher (an Account invited back as an Admin keeps its old Profile) and is not Removed.
    /// Lists every Newsletter it owns, whatever the status.
    fn find_publisher_detail(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<Option<PublisherDetail>, anyhow::Error>> + Send;

    /// The `page` of Profiles awaiting re-review, then those awaiting review, each by
    /// `review_requested_at`, oldest first. With a `status`, the `page` of Profiles in that
    /// Review Status instead, by `review_requested_at` (oldest first, never requested last) and
    /// then Account Id. Profiles of Removed Accounts, and of Accounts that are no longer
    /// Publishers, are left out.
    fn list_review_queue(
        &self,
        status: Option<ReviewStatus>,
        page: Page,
    ) -> impl Future<Output = Result<Vec<PublisherProfile>, anyhow::Error>> + Send;

    /// Store `profile`, including its `version`, and `event`.
    ///
    /// `expected_version` is the version the caller read before changing the Profile, and
    /// `profile.version` is one more ([PublisherProfile::next_version]). The whole Profile is
    /// guarded, not only its Review Status: MUST lock the row and check, atomically with
    /// writing, that its stored version is still `expected_version` (for example a `version`
    /// column read under `FOR UPDATE`, then set to `profile.version`), so no write made from an
    /// out-of-date Profile is stored, whichever fields it or the concurrent write changed.
    ///
    /// With a `message` (a review that owes the Publisher an email), `message` is recorded in the
    /// outbox in the same transaction, and MUST be recorded after the Profile's row is locked:
    /// the outbox orders review emails by when they were recorded, which is then the order the
    /// reviews of one Profile committed in.
    ///
    /// # Errors
    ///
    /// - [SaveProfileError::Changed] if the stored version differs. Nothing is stored, the
    ///   event and the message included.
    fn save_profile(
        &self,
        profile: &PublisherProfile,
        event: &AuditEvent,
        expected_version: u64,
        message: Option<&OutboxMessage<AccessOutbox>>,
    ) -> impl Future<Output = Result<(), SaveProfileError>> + Send;

    /// Store the Suspended `profile` and `event`, and unpublish every Published Newsletter the
    /// Publisher owns, keeping their Subscribers, in one transaction. Stores after `event` one
    /// [UnpublishCause::Suspended] event per Newsletter ([UnpublishCause::event]). Returns the
    /// Newsletters it unpublished.
    ///
    /// MUST lock the Profile's row, then the Publisher's Newsletters, so a publish that
    /// re-checks the Review Status under the Profile's lock either finishes first, and its
    /// Newsletter is unpublished here, or sees the suspension. Guards `expected_version` under
    /// that lock as [Self::save_profile] does, and records `message`, the suspension email, after
    /// the lock, as [Self::save_profile] records its message.
    ///
    /// # Errors
    ///
    /// - [SaveProfileError::Changed] if the stored version differs. Nothing is stored or
    ///   unpublished, the message included.
    fn suspend_publisher(
        &self,
        profile: &PublisherProfile,
        event: &AuditEvent,
        expected_version: u64,
        message: &OutboxMessage<AccessOutbox>,
    ) -> impl Future<Output = Result<Vec<NewsletterId>, SaveProfileError>> + Send;
}
