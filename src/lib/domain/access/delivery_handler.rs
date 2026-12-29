//! Decides, at send time, whether an access email still goes out.

use crate::domain::access::entities::account::Account;
use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::access_datastore::{
    AccessDatastorePort, InviteState, VerificationState,
};
use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
use crate::domain::access::values::{AccountStatus, InviteToken, Role, VerificationToken};
use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::ports::message_tokens::MessageTokensPort;
use crate::domain::outbox::ports::outbox_datastore::OutboxDatastorePort;
use crate::domain::outbox::values::claimed_message::ClaimedMessage;
use crate::domain::outbox::values::enums::DeliveryResult;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::outbox::values::outbox_payload::OutboxPayload;
use crate::domain::shared::ids::AccountId;

/// The kinds of the review emails. A newer one for the same Account makes an older one moot.
pub const REVIEW_KINDS: [OutboxKind; 4] = [
    OutboxKind::PublisherVerified,
    OutboxKind::PublisherRejected,
    OutboxKind::PublisherSuspended,
    OutboxKind::PublisherReinstated,
];

/// Delivers the access context's outbox messages and decides, at send time, whether each still
/// goes out.
///
/// - An Admin Invite goes out only while its Invite is usable and the token derived from the
///   message id is the one the Invite stores.
/// - A verification email goes out only while its Verification Token is usable and its Account is
///   still Unverified.
/// - "Already registered" and the four review emails go out only while their Account exists, is
///   not Removed and is still a Publisher.
/// - A review email is also abandoned when a newer review email for the Account is recorded.
///
/// The check order is: decode, Account exists, Account removed or not a Publisher, superseded
/// (review kinds only), send. Verification has its own order, see [`Self::deliver_verification`].
///
/// `O` is the outbox store, read only for the superseded rule.
#[derive(Debug, Clone)]
pub struct AccessDelivery<D, M, C, T, O> {
    datastore: D,
    mailer: M,
    codec: C,
    tokens: T,
    outbox: O,
}

impl<D, M, C, T, O> AccessDelivery<D, M, C, T, O>
where
    D: AccessDatastorePort,
    M: AccessMailerPort,
    C: AccessOutboxCodecPort,
    T: MessageTokensPort,
    O: OutboxDatastorePort,
{
    pub fn new(datastore: D, mailer: M, codec: C, tokens: T, outbox: O) -> Self {
        Self {
            datastore,
            mailer,
            codec,
            tokens,
            outbox,
        }
    }

    async fn deliver_admin_invite(&self, message: &ClaimedMessage) -> DeliveryResult {
        // The token is derived, never stored. A derived token that is not well formed means the
        // deriving port is broken, which a retry cannot fix.
        let derived = self.tokens.derive(&message.id);
        let Ok(token) = InviteToken::new(derived.as_str()) else {
            return DeliveryResult::Dead("derived token is not a valid invite token".to_string());
        };
        let invite = match self
            .datastore
            .find_invite_for_delivery(message.id.as_uuid(), &token)
            .await
        {
            Ok(Some(invite)) => invite,
            Ok(None) => return DeliveryResult::Dead("invite not found".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the invite");
                return DeliveryResult::Retryable("invite lookup failed".to_string());
            }
        };
        // The row is the one this message made, so a resend that replaced it left it Revoked. An
        // Invite that no longer stands is dropped whatever its token, so a replaced one is
        // "revoked" and not a changed key.
        match invite.state {
            InviteState::Usable => {}
            InviteState::Revoked => return DeliveryResult::Discarded("invite revoked".to_string()),
            InviteState::Accepted => {
                return DeliveryResult::Discarded("invite accepted".to_string());
            }
            InviteState::Expired => return DeliveryResult::Discarded("invite expired".to_string()),
        }
        if !invite.token_matches {
            return DeliveryResult::Dead("token key changed".to_string());
        }
        match self
            .mailer
            .send_invite(&message.id, &invite.email, &token)
            .await
        {
            Ok(()) => DeliveryResult::Delivered,
            Err(error) => error.into(),
        }
    }
}

impl<D, M, C, T, O> AccessDelivery<D, M, C, T, O>
where
    D: AccessDatastorePort,
    M: AccessMailerPort,
    C: AccessOutboxCodecPort,
    T: MessageTokensPort,
    O: OutboxDatastorePort,
{
    /// Order: token row exists, then the token's state (used, replaced, expired), then the Account
    /// is still Unverified, then the digest. A token that no longer stands is dropped whatever
    /// its digest, and a stale one for an Account that moved on is dropped for the more specific
    /// token reason first. The digest is last, as for Invites: a changed key only matters for an
    /// email that would otherwise go out.
    async fn deliver_verification(&self, message: &ClaimedMessage) -> DeliveryResult {
        let derived = self.tokens.derive(&message.id);
        let Ok(token) = VerificationToken::new(derived.as_str()) else {
            return DeliveryResult::Dead(
                "derived token is not a valid verification token".to_string(),
            );
        };
        let found = match self
            .datastore
            .find_verification_for_delivery(message.id.as_uuid(), &token)
            .await
        {
            Ok(Some(found)) => found,
            Ok(None) => return DeliveryResult::Dead("verification token not found".to_string()),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the verification token");
                return DeliveryResult::Retryable("verification lookup failed".to_string());
            }
        };
        match found.state {
            VerificationState::Usable => {}
            VerificationState::Used => {
                return DeliveryResult::Discarded("verification token used".to_string());
            }
            VerificationState::Replaced => {
                return DeliveryResult::Discarded("verification token replaced".to_string());
            }
            VerificationState::Expired => {
                return DeliveryResult::Discarded("verification token expired".to_string());
            }
        }
        if found.account.status() != AccountStatus::Unverified {
            return DeliveryResult::Discarded("account no longer unverified".to_string());
        }
        if !found.token_matches {
            return DeliveryResult::Dead("token key changed".to_string());
        }
        match self
            .mailer
            .send_verification(&message.id, found.account.email(), &token)
            .await
        {
            Ok(()) => DeliveryResult::Delivered,
            Err(error) => error.into(),
        }
    }

    /// The Account an "already registered" or review email is about, if it should still get one.
    /// A review email needs the Account to still be a Publisher; "already registered" goes to any
    /// Account that is not Removed, staff included, so an Admin or the Owner learns that someone
    /// tried to sign up with their address.
    async fn account_for(
        &self,
        id: AccountId,
        must_be_publisher: bool,
    ) -> Result<Account, DeliveryResult> {
        let account = match self.datastore.find_account(&id).await {
            Ok(Some(account)) => account,
            Ok(None) => return Err(DeliveryResult::Dead("account not found".to_string())),
            Err(error) => {
                tracing::warn!(error = %error, "could not look up the account");
                return Err(DeliveryResult::Retryable(
                    "account lookup failed".to_string(),
                ));
            }
        };
        if account.status() == AccountStatus::Removed {
            return Err(DeliveryResult::Discarded("account removed".to_string()));
        }
        if must_be_publisher && account.role() != Role::Publisher {
            return Err(DeliveryResult::Discarded(
                "account no longer a publisher".to_string(),
            ));
        }
        Ok(account)
    }

    /// Abandon a review email when a newer review email for the same Account is recorded, in any
    /// status. The reason names the newer message, and the log line carries ids only.
    async fn superseded(&self, message: &ClaimedMessage) -> Option<DeliveryResult> {
        match self
            .outbox
            .find_newer(message.subject_id, &REVIEW_KINDS, message.seq)
            .await
        {
            Ok(None) => None,
            Ok(Some((kind, newer))) => {
                tracing::info!(
                    message_id = %message.id.as_uuid(),
                    kind = message.kind.as_str(),
                    subject_id = %message.subject_id,
                    superseded_by = %newer.as_uuid(),
                    "review email superseded by a newer one",
                );
                Some(DeliveryResult::Discarded(format!(
                    "superseded by {} {}",
                    kind.as_str(),
                    newer.as_uuid()
                )))
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not check for a newer review email");
                Some(DeliveryResult::Retryable(
                    "superseded check failed".to_string(),
                ))
            }
        }
    }

    /// "Already registered" and the review emails: Account exists and is not Removed; for review
    /// emails only, it is still a Publisher and nothing newer is recorded; then send.
    async fn deliver_to_publisher(
        &self,
        message: &ClaimedMessage,
        payload: &AccessOutbox,
    ) -> DeliveryResult {
        let is_review = REVIEW_KINDS.contains(&payload.kind());
        let account = match self.account_for(payload.account_id(), is_review).await {
            Ok(account) => account,
            Err(result) => return result,
        };
        if is_review && let Some(result) = self.superseded(message).await {
            return result;
        }
        let sent = match payload {
            AccessOutbox::PublisherAlreadyRegistered { .. } => {
                self.mailer
                    .send_already_registered(&message.id, account.email())
                    .await
            }
            AccessOutbox::PublisherVerified { .. } => {
                self.mailer
                    .send_verified(&message.id, account.email())
                    .await
            }
            AccessOutbox::PublisherRejected { reason, .. } => {
                self.mailer
                    .send_rejected(&message.id, account.email(), reason)
                    .await
            }
            AccessOutbox::PublisherSuspended { reason, .. } => {
                self.mailer
                    .send_suspended(&message.id, account.email(), reason)
                    .await
            }
            AccessOutbox::PublisherReinstated { .. } => {
                self.mailer
                    .send_reinstated(&message.id, account.email())
                    .await
            }
            AccessOutbox::AdminInvite { .. } | AccessOutbox::PublisherVerification { .. } => {
                return DeliveryResult::Dead("kind has no account email".to_string());
            }
        };
        match sent {
            Ok(()) => DeliveryResult::Delivered,
            Err(error) => error.into(),
        }
    }
}

impl<D, M, C, T, O> DeliveryHandlerPort for AccessDelivery<D, M, C, T, O>
where
    D: AccessDatastorePort,
    M: AccessMailerPort,
    C: AccessOutboxCodecPort,
    T: MessageTokensPort,
    O: OutboxDatastorePort,
{
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![
            OutboxKind::AdminInvite,
            OutboxKind::PublisherVerification,
            OutboxKind::PublisherAlreadyRegistered,
            OutboxKind::PublisherVerified,
            OutboxKind::PublisherRejected,
            OutboxKind::PublisherSuspended,
            OutboxKind::PublisherReinstated,
        ]
    }

    async fn deliver(&self, message: &ClaimedMessage) -> DeliveryResult {
        let payload = match self.codec.decode(message.kind, &message.payload) {
            Ok(payload) => payload,
            Err(error) => {
                return DeliveryResult::Dead(format!("undecodable payload: {error}"));
            }
        };
        match payload {
            // The Invite's row id is the message id, so the payload's account is not needed.
            AccessOutbox::AdminInvite { .. } => self.deliver_admin_invite(message).await,
            AccessOutbox::PublisherVerification { .. } => self.deliver_verification(message).await,
            other => self.deliver_to_publisher(message, &other).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AccessDelivery;
    use crate::domain::access::entities::account::Account;
    use crate::domain::access::entities::id::{InviteId, LoginAttemptId, SessionId};
    use crate::domain::access::entities::publisher_profile::PublisherProfile;
    use crate::domain::access::outbox::AccessOutbox;
    use crate::domain::access::ports::access_datastore::{
        AcceptInviteStoreError, AccessDatastorePort, ConsumeVerificationError, InsertOwnerError,
        InsertPublisherError, InviteDelivery, InviteState, RemoveAccountStoreError, RequestOutcome,
        RotateOutcome, SaveInviteError, SaveProfileError, StartSessionError, StoredRefreshToken,
        StoredVerification, TakeOverSignUpError, VerificationDelivery, VerificationState,
    };
    use crate::domain::access::ports::access_mailer::AccessMailerPort;
    use crate::domain::access::ports::dto::admin::ListedAccount;
    use crate::domain::access::ports::dto::publisher::PublisherDetail;
    use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
    use crate::domain::access::values::{
        AccountStatus, InviteToken, PasswordHash, Reason, RefreshToken, ReviewStatus, Role,
        VerificationToken,
    };
    use crate::domain::audit::AuditEvent;
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
    use crate::domain::outbox::ports::message_tokens::{DerivedToken, MessageTokensPort};
    use crate::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
    use crate::domain::outbox::values::claimed_message::ClaimedMessage;
    use crate::domain::outbox::values::encoded_payload::EncodedPayload;
    use crate::domain::outbox::values::enums::{Completion, DeliveryResult, SendError};
    use crate::domain::outbox::values::ids::{ClaimId, OutboxMessageId};
    use crate::domain::outbox::values::outbox_kind::OutboxKind;
    use crate::domain::outbox::values::outbox_message::OutboxMessage;
    use crate::domain::shared::ids::{AccountId, NewsletterId};
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    /// What the datastore answers to the Invite lookup.
    #[derive(Clone, Default)]
    struct FakeDatastore {
        invite: Arc<Mutex<Option<InviteDelivery>>>,
        verification: Arc<Mutex<Option<VerificationDelivery>>>,
        account: Arc<Mutex<Option<Account>>>,
        lookup_fails: Arc<Mutex<bool>>,
        /// The id and token of every lookup.
        lookups: Arc<Mutex<Vec<(Uuid, String)>>>,
    }

    impl AccessDatastorePort for FakeDatastore {
        async fn find_invite_for_delivery(
            &self,
            id: Uuid,
            token: &InviteToken,
        ) -> Result<Option<InviteDelivery>, anyhow::Error> {
            self.lookups
                .lock()
                .unwrap()
                .push((id, token.as_ref().to_string()));
            if *self.lookup_fails.lock().unwrap() {
                return Err(anyhow::anyhow!("connection reset by peer"));
            }
            Ok(self.invite.lock().unwrap().clone())
        }

        async fn find_account_by_email(
            &self,
            _: &EmailAddress,
        ) -> Result<Option<Account>, anyhow::Error> {
            unimplemented!()
        }

        async fn find_account(&self, _: &AccountId) -> Result<Option<Account>, anyhow::Error> {
            if *self.lookup_fails.lock().unwrap() {
                return Err(anyhow::anyhow!("connection reset by peer"));
            }
            Ok(self.account.lock().unwrap().clone())
        }

        async fn find_verification_for_delivery(
            &self,
            id: Uuid,
            token: &VerificationToken,
        ) -> Result<Option<VerificationDelivery>, anyhow::Error> {
            self.lookups
                .lock()
                .unwrap()
                .push((id, token.as_ref().to_string()));
            if *self.lookup_fails.lock().unwrap() {
                return Err(anyhow::anyhow!("connection reset by peer"));
            }
            Ok(self.verification.lock().unwrap().clone())
        }

        async fn find_password_hash(
            &self,
            _: &AccountId,
        ) -> Result<Option<PasswordHash>, anyhow::Error> {
            unimplemented!()
        }

        async fn list_accounts(&self) -> Result<Vec<ListedAccount>, anyhow::Error> {
            unimplemented!()
        }

        async fn insert_owner(
            &self,
            _: &Account,
            _: &PasswordHash,
            _: &AuditEvent,
        ) -> Result<(), InsertOwnerError> {
            unimplemented!()
        }

        async fn save_invite(
            &self,
            _: &Account,
            _: Option<AccountStatus>,
            _: &InviteToken,
            _: &AccountId,
            _: DateTime<Utc>,
            _: &AuditEvent,
            _: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), SaveInviteError> {
            unimplemented!()
        }

        async fn take_over_abandoned_sign_up(
            &self,
            _: &Account,
            _: &InviteToken,
            _: &AccountId,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
            _: &AuditEvent,
            _: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), TakeOverSignUpError> {
            unimplemented!()
        }

        async fn revoke_invites(&self, _: &AccountId, _: &AuditEvent) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn find_usable_invite(
            &self,
            _: &InviteToken,
            _: DateTime<Utc>,
        ) -> Result<Option<(InviteId, Account)>, anyhow::Error> {
            unimplemented!()
        }

        async fn accept_invite(
            &self,
            _: InviteId,
            _: &Account,
            _: &PasswordHash,
            _: &AuditEvent,
        ) -> Result<(), AcceptInviteStoreError> {
            unimplemented!()
        }

        async fn remove_account(
            &self,
            _: &Account,
            _: &AuditEvent,
        ) -> Result<(), RemoveAccountStoreError> {
            unimplemented!()
        }

        async fn set_password(
            &self,
            _: &AccountId,
            _: &PasswordHash,
            _: &AuditEvent,
        ) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn record_login_attempt(
            &self,
            _: &EmailAddress,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
        ) -> Result<LoginAttemptId, anyhow::Error> {
            unimplemented!()
        }

        async fn mark_login_attempt_succeeded(
            &self,
            _: &LoginAttemptId,
        ) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn find_login_failures(
            &self,
            _: &EmailAddress,
            _: DateTime<Utc>,
        ) -> Result<Vec<DateTime<Utc>>, anyhow::Error> {
            unimplemented!()
        }

        async fn start_session(
            &self,
            _: &AccountId,
            _: &PasswordHash,
            _: &SessionId,
            _: &RefreshToken,
            _: DateTime<Utc>,
            _: &AuditEvent,
        ) -> Result<(), StartSessionError> {
            unimplemented!()
        }

        async fn find_refresh_token(
            &self,
            _: &RefreshToken,
        ) -> Result<Option<StoredRefreshToken>, anyhow::Error> {
            unimplemented!()
        }

        async fn rotate_refresh_token(
            &self,
            _: &RefreshToken,
            _: &RefreshToken,
            _: DateTime<Utc>,
        ) -> Result<RotateOutcome, anyhow::Error> {
            unimplemented!()
        }

        async fn revoke_session(&self, _: &SessionId, _: &AuditEvent) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn find_live_session_account(
            &self,
            _: &SessionId,
        ) -> Result<Option<Account>, anyhow::Error> {
            unimplemented!()
        }

        async fn insert_publisher(
            &self,
            _: &Account,
            _: &PublisherProfile,
            _: &VerificationToken,
            _: DateTime<Utc>,
            _: &AuditEvent,
            _: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), InsertPublisherError> {
            unimplemented!()
        }

        async fn find_verification(
            &self,
            _: &VerificationToken,
        ) -> Result<Option<StoredVerification>, anyhow::Error> {
            unimplemented!()
        }

        async fn consume_verification(
            &self,
            _: &VerificationToken,
            _: &Account,
            _: &PasswordHash,
            _: &AuditEvent,
        ) -> Result<(), ConsumeVerificationError> {
            unimplemented!()
        }

        async fn record_verification_request(
            &self,
            _: &EmailAddress,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
            _: usize,
        ) -> Result<RequestOutcome, anyhow::Error> {
            unimplemented!()
        }

        async fn delete_verification_requests_before(
            &self,
            _: DateTime<Utc>,
        ) -> Result<u64, anyhow::Error> {
            unimplemented!()
        }

        async fn replace_verification_token(
            &self,
            _: &AccountId,
            _: &VerificationToken,
            _: DateTime<Utc>,
            _: &AuditEvent,
            _: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn enqueue_access_message(
            &self,
            _: &OutboxMessage<AccessOutbox>,
        ) -> Result<(), anyhow::Error> {
            unimplemented!()
        }

        async fn find_publisher_profile(
            &self,
            _: &AccountId,
        ) -> Result<Option<PublisherProfile>, anyhow::Error> {
            unimplemented!()
        }

        async fn find_publisher_detail(
            &self,
            _: &AccountId,
        ) -> Result<Option<PublisherDetail>, anyhow::Error> {
            unimplemented!()
        }

        async fn list_review_queue(
            &self,
            _: Option<ReviewStatus>,
            _: Page,
        ) -> Result<Vec<PublisherProfile>, anyhow::Error> {
            unimplemented!()
        }

        async fn save_profile(
            &self,
            _: &PublisherProfile,
            _: &AuditEvent,
            _: u64,
            _: Option<&OutboxMessage<AccessOutbox>>,
        ) -> Result<(), SaveProfileError> {
            unimplemented!()
        }

        async fn suspend_publisher(
            &self,
            _: &PublisherProfile,
            _: &AuditEvent,
            _: u64,
            _: &OutboxMessage<AccessOutbox>,
        ) -> Result<Vec<NewsletterId>, SaveProfileError> {
            unimplemented!()
        }
    }

    /// Method, key, address and the token or reason the email carried.
    type Sent = (&'static str, OutboxMessageId, String, String);

    /// Records every send; answers `outcome`.
    #[derive(Clone, Default)]
    struct RecordingMailer {
        sent: Arc<Mutex<Vec<Sent>>>,
        outcome: Arc<Mutex<Option<SendError>>>,
    }

    impl AccessMailerPort for RecordingMailer {
        async fn send_invite(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
            token: &InviteToken,
        ) -> Result<(), SendError> {
            self.record("invite", key, email, token.as_ref())
        }

        async fn send_verification(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
            token: &VerificationToken,
        ) -> Result<(), SendError> {
            self.record("verification", key, email, token.as_ref())
        }

        async fn send_already_registered(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
        ) -> Result<(), SendError> {
            self.record("already_registered", key, email, "")
        }

        async fn send_verified(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
        ) -> Result<(), SendError> {
            self.record("verified", key, email, "")
        }

        async fn send_rejected(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
            reason: &Reason,
        ) -> Result<(), SendError> {
            self.record("rejected", key, email, reason.as_ref())
        }

        async fn send_suspended(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
            reason: &Reason,
        ) -> Result<(), SendError> {
            self.record("suspended", key, email, reason.as_ref())
        }

        async fn send_reinstated(
            &self,
            key: &OutboxMessageId,
            email: &EmailAddress,
        ) -> Result<(), SendError> {
            self.record("reinstated", key, email, "")
        }
    }

    impl RecordingMailer {
        fn record(
            &self,
            method: &'static str,
            key: &OutboxMessageId,
            email: &EmailAddress,
            detail: &str,
        ) -> Result<(), SendError> {
            self.sent.lock().unwrap().push((
                method,
                *key,
                email.as_ref().to_string(),
                detail.to_string(),
            ));
            match self.outcome.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    /// Decodes to a fixed payload, or fails.
    #[derive(Clone)]
    struct FakeCodec(Option<AccessOutbox>);

    impl AccessOutboxCodecPort for FakeCodec {
        fn encode(&self, _: &AccessOutbox) -> EncodedPayload {
            EncodedPayload {
                version: 1,
                json: String::new(),
            }
        }

        fn decode(&self, _: OutboxKind, _: &EncodedPayload) -> Result<AccessOutbox, anyhow::Error> {
            self.0.clone().ok_or_else(|| anyhow::anyhow!("bad json"))
        }
    }

    /// Derives the same token for every id.
    #[derive(Clone)]
    struct FixedTokens(String);

    impl MessageTokensPort for FixedTokens {
        fn derive(&self, _: &OutboxMessageId) -> DerivedToken {
            DerivedToken::new(self.0.clone())
        }
    }

    type Query = (Uuid, Vec<OutboxKind>, i64);

    /// The outbox store as the superseded rule reads it: answers `newer`, and records each query.
    #[derive(Clone, Default)]
    struct FakeOutbox {
        newer: Arc<Mutex<Option<(OutboxKind, OutboxMessageId)>>>,
        queries: Arc<Mutex<Vec<Query>>>,
    }

    impl OutboxDatastorePort for FakeOutbox {
        async fn claim_due(
            &self,
            _: u32,
            _: TimeDelta,
            _: &[OutboxKind],
        ) -> Result<Vec<ClaimedMessage>, anyhow::Error> {
            unimplemented!()
        }
        async fn complete(
            &self,
            _: &OutboxMessageId,
            _: &ClaimId,
            _: &Completion,
        ) -> Result<(), CompleteError> {
            unimplemented!()
        }
        async fn find_newer(
            &self,
            subject_id: Uuid,
            kinds: &[OutboxKind],
            after_seq: i64,
        ) -> Result<Option<(OutboxKind, OutboxMessageId)>, anyhow::Error> {
            self.queries
                .lock()
                .unwrap()
                .push((subject_id, kinds.to_vec(), after_seq));
            Ok(*self.newer.lock().unwrap())
        }
    }

    type Handler =
        AccessDelivery<FakeDatastore, RecordingMailer, FakeCodec, FixedTokens, FakeOutbox>;

    struct Fixture {
        datastore: FakeDatastore,
        mailer: RecordingMailer,
        outbox: FakeOutbox,
        token: String,
        account_id: AccountId,
        message: ClaimedMessage,
        handler: Handler,
    }

    fn fixture_with(invite: Option<(InviteState, bool)>) -> Fixture {
        let account_id = AccountId::new();
        let token = InviteToken::generate().as_ref().to_string();
        let datastore = FakeDatastore::default();
        *datastore.invite.lock().unwrap() = invite.map(|(state, token_matches)| InviteDelivery {
            email: EmailAddress::new("ada@example.com").unwrap(),
            state,
            token_matches,
        });
        let mailer = RecordingMailer::default();
        let codec = FakeCodec(Some(AccessOutbox::AdminInvite { account_id }));
        let outbox = FakeOutbox::default();
        Fixture {
            handler: AccessDelivery::new(
                datastore.clone(),
                mailer.clone(),
                codec,
                FixedTokens(token.clone()),
                outbox.clone(),
            ),
            datastore,
            mailer,
            outbox,
            token,
            account_id,
            message: ClaimedMessage {
                id: OutboxMessageId::new(),
                claim_id: ClaimId::new(),
                seq: 1,
                kind: OutboxKind::AdminInvite,
                subject_id: account_id.as_uuid(),
                attempts: 1,
                payload: EncodedPayload {
                    version: 1,
                    json: String::new(),
                },
            },
        }
    }

    fn fixture(state: InviteState) -> Fixture {
        fixture_with(Some((state, true)))
    }

    #[test]
    fn it_delivers_the_seven_access_kinds() {
        let f = fixture(InviteState::Usable);
        assert_eq!(
            f.handler.kinds(),
            vec![
                OutboxKind::AdminInvite,
                OutboxKind::PublisherVerification,
                OutboxKind::PublisherAlreadyRegistered,
                OutboxKind::PublisherVerified,
                OutboxKind::PublisherRejected,
                OutboxKind::PublisherSuspended,
                OutboxKind::PublisherReinstated,
            ]
        );
    }

    #[tokio::test]
    async fn a_usable_invite_is_sent_with_the_derived_token_under_the_message_id() {
        let f = fixture(InviteState::Usable);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert_eq!(
            *f.mailer.sent.lock().unwrap(),
            vec![(
                "invite",
                f.message.id,
                "ada@example.com".to_string(),
                f.token.clone()
            )]
        );
        assert_eq!(
            *f.datastore.lookups.lock().unwrap(),
            vec![(f.message.id.as_uuid(), f.token.clone())]
        );
    }

    #[tokio::test]
    async fn the_lookup_is_by_the_message_id_not_the_account_id() {
        let f = fixture(InviteState::Usable);

        f.handler.deliver(&f.message).await;

        let lookups = f.datastore.lookups.lock().unwrap();
        assert_eq!(lookups.len(), 1);
        assert_eq!(lookups[0].0, f.message.id.as_uuid());
        assert_ne!(lookups[0].0, f.account_id.as_uuid());
    }

    #[tokio::test]
    async fn a_revoked_accepted_or_expired_invite_is_discarded_and_nothing_is_sent() {
        for (state, reason) in [
            (InviteState::Revoked, "invite revoked"),
            (InviteState::Accepted, "invite accepted"),
            (InviteState::Expired, "invite expired"),
        ] {
            let f = fixture(state);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded(reason.to_string())
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_revoked_invite_is_discarded_even_when_the_key_changed() {
        let f = fixture_with(Some((InviteState::Revoked, false)));

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Discarded("invite revoked".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_missing_invite_is_dead() {
        let f = fixture_with(None);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("invite not found".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_token_that_does_not_match_the_stored_digest_is_dead() {
        let f = fixture_with(Some((InviteState::Usable, false)));

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("token key changed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_lookup_is_retryable_and_sends_nothing() {
        let f = fixture(InviteState::Usable);
        *f.datastore.lookup_fails.lock().unwrap() = true;

        let result = f.handler.deliver(&f.message).await;

        assert_eq!(
            result,
            DeliveryResult::Retryable("invite lookup failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_malformed_derived_token_is_dead_and_never_looked_up() {
        let mut f = fixture(InviteState::Usable);
        f.handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(Some(AccessOutbox::AdminInvite {
                account_id: f.account_id,
            })),
            FixedTokens("not hex".to_string()),
            f.outbox.clone(),
        );

        assert!(matches!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead(_)
        ));
        assert!(f.datastore.lookups.lock().unwrap().is_empty());
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn send_failures_map_to_the_outcomes() {
        for (error, expected) in [
            (
                SendError::Retryable("Resend answered with status 503".into()),
                DeliveryResult::Retryable("Resend answered with status 503".into()),
            ),
            (
                SendError::Rejected("Resend rejected the message (422)".into()),
                DeliveryResult::Dead("Resend rejected the message (422)".into()),
            ),
        ] {
            let f = fixture(InviteState::Usable);
            *f.mailer.outcome.lock().unwrap() = Some(error);

            assert_eq!(f.handler.deliver(&f.message).await, expected);
        }
    }

    #[tokio::test]
    async fn an_undecodable_payload_is_dead_and_sends_nothing() {
        let mut f = fixture(InviteState::Usable);
        f.handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(None),
            FixedTokens(f.token.clone()),
            f.outbox.clone(),
        );

        let result = f.handler.deliver(&f.message).await;

        assert_eq!(
            result,
            DeliveryResult::Dead("undecodable payload: bad json".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
        assert!(f.datastore.lookups.lock().unwrap().is_empty());
    }

    // ---- Publisher emails ----

    fn publisher(status: AccountStatus) -> Account {
        Account::restore(
            AccountId::new(),
            EmailAddress::new("pat@example.com").unwrap(),
            Role::Publisher,
            status,
        )
    }

    fn reason() -> Reason {
        Reason::new("no website").unwrap()
    }

    /// A handler for `payload`, whose datastore knows `account` and `verification`.
    fn publisher_fixture(
        kind: OutboxKind,
        payload: impl FnOnce(AccountId) -> AccessOutbox,
        account: Option<Account>,
        verification: Option<VerificationDelivery>,
    ) -> Fixture {
        let mut f = fixture(InviteState::Usable);
        let account_id = account.as_ref().map_or(f.account_id, Account::id);
        *f.datastore.account.lock().unwrap() = account;
        *f.datastore.verification.lock().unwrap() = verification;
        f.handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(Some(payload(account_id))),
            FixedTokens(f.token.clone()),
            f.outbox.clone(),
        );
        f.message.kind = kind;
        f.message.subject_id = account_id.as_uuid();
        f.message.seq = 7;
        f
    }

    fn verification_fixture(
        state: VerificationState,
        status: AccountStatus,
        token_matches: bool,
    ) -> Fixture {
        let account = publisher(status);
        let delivery = VerificationDelivery {
            account: account.clone(),
            state,
            token_matches,
        };
        publisher_fixture(
            OutboxKind::PublisherVerification,
            |account_id| AccessOutbox::PublisherVerification { account_id },
            Some(account),
            Some(delivery),
        )
    }

    type Payload = fn(AccountId) -> AccessOutbox;
    type AccountCase = (OutboxKind, Payload, &'static str, bool);

    /// The kind, its payload, and the method that sends it.
    fn account_kinds() -> Vec<AccountCase> {
        vec![
            (
                OutboxKind::PublisherAlreadyRegistered,
                |account_id| AccessOutbox::PublisherAlreadyRegistered { account_id },
                "already_registered",
                false,
            ),
            (
                OutboxKind::PublisherVerified,
                |account_id| AccessOutbox::PublisherVerified { account_id },
                "verified",
                true,
            ),
            (
                OutboxKind::PublisherRejected,
                |account_id| AccessOutbox::PublisherRejected {
                    account_id,
                    reason: Reason::new("no website").unwrap(),
                },
                "rejected",
                true,
            ),
            (
                OutboxKind::PublisherSuspended,
                |account_id| AccessOutbox::PublisherSuspended {
                    account_id,
                    reason: Reason::new("no website").unwrap(),
                },
                "suspended",
                true,
            ),
            (
                OutboxKind::PublisherReinstated,
                |account_id| AccessOutbox::PublisherReinstated { account_id },
                "reinstated",
                true,
            ),
        ]
    }

    #[tokio::test]
    async fn a_usable_verification_for_an_unverified_account_is_sent_with_the_derived_token() {
        let f = verification_fixture(VerificationState::Usable, AccountStatus::Unverified, true);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert_eq!(
            *f.mailer.sent.lock().unwrap(),
            vec![(
                "verification",
                f.message.id,
                "pat@example.com".to_string(),
                f.token.clone()
            )]
        );
        assert_eq!(
            *f.datastore.lookups.lock().unwrap(),
            vec![(f.message.id.as_uuid(), f.token.clone())]
        );
    }

    #[tokio::test]
    async fn a_used_replaced_or_expired_verification_is_discarded() {
        for (state, reason) in [
            (VerificationState::Used, "verification token used"),
            (VerificationState::Replaced, "verification token replaced"),
            (VerificationState::Expired, "verification token expired"),
        ] {
            let f = verification_fixture(state, AccountStatus::Unverified, true);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded(reason.to_string())
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_verification_for_an_account_that_is_no_longer_unverified_is_discarded() {
        for status in [
            AccountStatus::Active,
            AccountStatus::Invited,
            AccountStatus::Removed,
        ] {
            let f = verification_fixture(VerificationState::Usable, status, true);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded("account no longer unverified".to_string())
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_missing_verification_token_is_dead() {
        let f = publisher_fixture(
            OutboxKind::PublisherVerification,
            |account_id| AccessOutbox::PublisherVerification { account_id },
            None,
            None,
        );

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("verification token not found".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_verification_token_whose_digest_differs_is_dead() {
        let f = verification_fixture(VerificationState::Usable, AccountStatus::Unverified, false);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead("token key changed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_replaced_verification_is_discarded_even_when_the_key_changed() {
        let f = verification_fixture(
            VerificationState::Replaced,
            AccountStatus::Unverified,
            false,
        );

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Discarded("verification token replaced".to_string())
        );
    }

    #[tokio::test]
    async fn a_failed_verification_lookup_is_retryable() {
        let f = verification_fixture(VerificationState::Usable, AccountStatus::Unverified, true);
        *f.datastore.lookup_fails.lock().unwrap() = true;

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Retryable("verification lookup failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_malformed_derived_token_for_a_verification_is_dead_and_never_looked_up() {
        let mut f =
            verification_fixture(VerificationState::Usable, AccountStatus::Unverified, true);
        f.handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(Some(AccessOutbox::PublisherVerification {
                account_id: f.account_id,
            })),
            FixedTokens("not hex".to_string()),
            f.outbox.clone(),
        );

        assert!(matches!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead(_)
        ));
        assert!(f.datastore.lookups.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn account_emails_are_sent_to_a_publisher_under_the_message_id() {
        for (kind, payload, method, _) in account_kinds() {
            let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Delivered,
                "{method}"
            );
            let sent = f.mailer.sent.lock().unwrap();
            assert_eq!(sent.len(), 1, "{method}");
            assert_eq!(sent[0].0, method);
            assert_eq!(sent[0].1, f.message.id);
            assert_eq!(sent[0].2, "pat@example.com");
        }
    }

    #[tokio::test]
    async fn rejected_and_suspended_emails_carry_the_payloads_reason() {
        for (kind, payload, method, _) in account_kinds() {
            if method != "rejected" && method != "suspended" {
                continue;
            }
            let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);

            f.handler.deliver(&f.message).await;

            assert_eq!(f.mailer.sent.lock().unwrap()[0].3, reason().as_ref());
        }
    }

    #[tokio::test]
    async fn a_removed_account_gets_no_account_email() {
        for (kind, payload, method, _) in account_kinds() {
            let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Removed)), None);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded("account removed".to_string()),
                "{method}"
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn an_account_that_is_no_longer_a_publisher_gets_no_review_email() {
        for (kind, payload, method, is_review) in account_kinds() {
            if !is_review {
                continue;
            }
            let admin = Account::restore(
                AccountId::new(),
                EmailAddress::new("pat@example.com").unwrap(),
                Role::Admin,
                AccountStatus::Invited,
            );
            let f = publisher_fixture(kind, payload, Some(admin), None);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded("account no longer a publisher".to_string()),
                "{method}"
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn already_registered_warns_staff_too() {
        for role in [Role::Admin, Role::Owner] {
            let (kind, payload, method, _) = account_kinds().remove(0);
            assert_eq!(method, "already_registered");
            let staff = Account::restore(
                AccountId::new(),
                EmailAddress::new("pat@example.com").unwrap(),
                role,
                AccountStatus::Active,
            );
            let f = publisher_fixture(kind, payload, Some(staff), None);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Delivered,
                "{role:?}"
            );
            let sent = f.mailer.sent.lock().unwrap();
            assert_eq!(sent.len(), 1, "{role:?}");
            assert_eq!(sent[0].0, "already_registered");
            assert_eq!(sent[0].2, "pat@example.com");
        }
    }

    #[tokio::test]
    async fn a_missing_account_is_dead_for_every_account_email() {
        for (kind, payload, method, _) in account_kinds() {
            let f = publisher_fixture(kind, payload, None, None);

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Dead("account not found".to_string()),
                "{method}"
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_failed_account_lookup_is_retryable() {
        let (kind, payload, _, _) = account_kinds().remove(1);
        let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);
        *f.datastore.lookup_fails.lock().unwrap() = true;

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Retryable("account lookup failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_review_email_with_a_newer_one_is_discarded_and_not_sent() {
        let newer = OutboxMessageId::new();
        for (kind, payload, method, reviews) in account_kinds() {
            if !reviews {
                continue;
            }
            let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);
            *f.outbox.newer.lock().unwrap() = Some((OutboxKind::PublisherSuspended, newer));

            assert_eq!(
                f.handler.deliver(&f.message).await,
                DeliveryResult::Discarded(format!(
                    "superseded by publisher_suspended {}",
                    newer.as_uuid()
                )),
                "{method}"
            );
            assert!(f.mailer.sent.lock().unwrap().is_empty());
            assert_eq!(
                *f.outbox.queries.lock().unwrap(),
                vec![(
                    f.message.subject_id,
                    vec![
                        OutboxKind::PublisherVerified,
                        OutboxKind::PublisherRejected,
                        OutboxKind::PublisherSuspended,
                        OutboxKind::PublisherReinstated,
                    ],
                    7
                )]
            );
        }
    }

    #[tokio::test]
    async fn a_review_email_with_no_newer_one_is_sent() {
        let (kind, payload, _, _) = account_kinds().remove(3);
        let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert_eq!(f.outbox.queries.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn already_registered_is_never_superseded_and_never_asks() {
        let (kind, payload, _, _) = account_kinds().remove(0);
        let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);
        *f.outbox.newer.lock().unwrap() =
            Some((OutboxKind::PublisherSuspended, OutboxMessageId::new()));

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Delivered
        );
        assert!(f.outbox.queries.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_account_checks_come_before_the_superseded_check() {
        let (kind, payload, _, _) = account_kinds().remove(1);
        let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Removed)), None);
        *f.outbox.newer.lock().unwrap() =
            Some((OutboxKind::PublisherSuspended, OutboxMessageId::new()));

        assert_eq!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Discarded("account removed".to_string())
        );
        assert!(f.outbox.queries.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_superseded_check_is_retryable_and_sends_nothing() {
        let (kind, payload, _, _) = account_kinds().remove(1);
        let f = publisher_fixture(kind, payload, Some(publisher(AccountStatus::Active)), None);
        // A store that fails the check, in place of the fake's answer.
        #[derive(Clone)]
        struct FailingOutbox;
        impl OutboxDatastorePort for FailingOutbox {
            async fn claim_due(
                &self,
                _: u32,
                _: TimeDelta,
                _: &[OutboxKind],
            ) -> Result<Vec<ClaimedMessage>, anyhow::Error> {
                unimplemented!()
            }
            async fn complete(
                &self,
                _: &OutboxMessageId,
                _: &ClaimId,
                _: &Completion,
            ) -> Result<(), CompleteError> {
                unimplemented!()
            }
            async fn find_newer(
                &self,
                _: Uuid,
                _: &[OutboxKind],
                _: i64,
            ) -> Result<Option<(OutboxKind, OutboxMessageId)>, anyhow::Error> {
                Err(anyhow::anyhow!("connection reset by peer"))
            }
        }
        let handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(Some(AccessOutbox::PublisherVerified {
                account_id: f.account_id,
            })),
            FixedTokens(f.token.clone()),
            FailingOutbox,
        );

        assert_eq!(
            handler.deliver(&f.message).await,
            DeliveryResult::Retryable("superseded check failed".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }
}
