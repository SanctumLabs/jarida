//! Decides, at send time, whether an access email still goes out.

use std::marker::PhantomData;

use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::access_datastore::{AccessDatastorePort, InviteState};
use crate::domain::access::ports::access_mailer::AccessMailerPort;
use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
use crate::domain::access::values::InviteToken;
use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
use crate::domain::outbox::ports::message_tokens::MessageTokensPort;
use crate::domain::outbox::ports::outbox_datastore::OutboxDatastorePort;
use crate::domain::outbox::values::{ClaimedMessage, DeliveryResult, OutboxKind, OutboxPayload};

/// Delivers the access context's outbox messages. In this version it handles Admin Invites: one
/// goes out only while its Invite is usable and the token derived from the message id is the one
/// the Invite stores.
///
/// `O` is the outbox store. The rule that drops a review email once a newer one exists will read
/// it (`find_newer`); the Invite rule does not, so it is held as a type only.
#[derive(Debug, Clone)]
pub struct AccessDelivery<D, M, C, T, O> {
    datastore: D,
    mailer: M,
    codec: C,
    tokens: T,
    outbox: PhantomData<fn() -> O>,
}

impl<D, M, C, T, O> AccessDelivery<D, M, C, T, O>
where
    D: AccessDatastorePort,
    M: AccessMailerPort,
    C: AccessOutboxCodecPort,
    T: MessageTokensPort,
    O: OutboxDatastorePort,
{
    pub fn new(datastore: D, mailer: M, codec: C, tokens: T) -> Self {
        Self {
            datastore,
            mailer,
            codec,
            tokens,
            outbox: PhantomData,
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

impl<D, M, C, T, O> DeliveryHandlerPort for AccessDelivery<D, M, C, T, O>
where
    D: AccessDatastorePort,
    M: AccessMailerPort,
    C: AccessOutboxCodecPort,
    T: MessageTokensPort,
    O: OutboxDatastorePort,
{
    fn kinds(&self) -> Vec<OutboxKind> {
        vec![OutboxKind::AdminInvite]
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
            other => DeliveryResult::Dead(format!("no handler yet for {}", other.kind().as_str())),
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
        StoredVerification, TakeOverSignUpError,
    };
    use crate::domain::access::ports::access_mailer::AccessMailerPort;
    use crate::domain::access::ports::dto::publisher::PublisherDetail;
    use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
    use crate::domain::access::values::{
        AccountStatus, InviteToken, PasswordHash, RefreshToken, ReviewStatus, VerificationToken,
    };
    use crate::domain::audit::AuditEvent;
    use crate::domain::newsletter::ports::dto::newsletter::Page;
    use crate::domain::outbox::ports::delivery_handler::DeliveryHandlerPort;
    use crate::domain::outbox::ports::message_tokens::{DerivedToken, MessageTokensPort};
    use crate::domain::outbox::ports::outbox_datastore::{CompleteError, OutboxDatastorePort};
    use crate::domain::outbox::values::{
        ClaimId, ClaimedMessage, Completion, DeliveryResult, EncodedPayload, OutboxKind,
        OutboxMessage, OutboxMessageId, SendError,
    };
    use crate::domain::shared::ids::{AccountId, NewsletterId};
    use crate::domain::shared::values::email::EmailAddress;
    use chrono::{DateTime, TimeDelta, Utc};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    /// What the datastore answers to the Invite lookup.
    #[derive(Clone, Default)]
    struct FakeDatastore {
        invite: Arc<Mutex<Option<InviteDelivery>>>,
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
            unimplemented!()
        }

        async fn find_password_hash(
            &self,
            _: &AccountId,
        ) -> Result<Option<PasswordHash>, anyhow::Error> {
            unimplemented!()
        }

        async fn list_accounts(&self) -> Result<Vec<Account>, anyhow::Error> {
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
        ) -> Result<(), SaveProfileError> {
            unimplemented!()
        }

        async fn suspend_publisher(
            &self,
            _: &PublisherProfile,
            _: &AuditEvent,
            _: u64,
        ) -> Result<Vec<NewsletterId>, SaveProfileError> {
            unimplemented!()
        }
    }

    type Sent = (OutboxMessageId, String, String);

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
            self.sent.lock().unwrap().push((
                *key,
                email.as_ref().to_string(),
                token.as_ref().to_string(),
            ));
            match self.outcome.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        async fn send_verification(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
            _: &crate::domain::access::values::VerificationToken,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
        }

        async fn send_already_registered(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
        }

        async fn send_verified(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
        }

        async fn send_rejected(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
            _: &crate::domain::access::values::Reason,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
        }

        async fn send_suspended(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
            _: &crate::domain::access::values::Reason,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
        }

        async fn send_reinstated(
            &self,
            _: &OutboxMessageId,
            _: &EmailAddress,
        ) -> Result<(), SendError> {
            unimplemented!("the Publisher emails reach the handler in a later task")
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

    /// The outbox store is never read by the Invite rule.
    #[derive(Clone)]
    struct NoOutbox;

    impl OutboxDatastorePort for NoOutbox {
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
            unimplemented!()
        }
    }

    type Handler = AccessDelivery<FakeDatastore, RecordingMailer, FakeCodec, FixedTokens, NoOutbox>;

    struct Fixture {
        datastore: FakeDatastore,
        mailer: RecordingMailer,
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
        Fixture {
            handler: AccessDelivery::new(
                datastore.clone(),
                mailer.clone(),
                codec,
                FixedTokens(token.clone()),
            ),
            datastore,
            mailer,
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
    fn it_delivers_admin_invites() {
        let f = fixture(InviteState::Usable);
        assert_eq!(f.handler.kinds(), vec![OutboxKind::AdminInvite]);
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
            vec![(f.message.id, "ada@example.com".to_string(), f.token.clone())]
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
        );

        let result = f.handler.deliver(&f.message).await;

        assert_eq!(
            result,
            DeliveryResult::Dead("undecodable payload: bad json".to_string())
        );
        assert!(f.mailer.sent.lock().unwrap().is_empty());
        assert!(f.datastore.lookups.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_kind_without_a_handler_yet_is_dead() {
        let mut f = fixture(InviteState::Usable);
        f.handler = AccessDelivery::new(
            f.datastore.clone(),
            f.mailer.clone(),
            FakeCodec(Some(AccessOutbox::PublisherVerified {
                account_id: f.account_id,
            })),
            FixedTokens(f.token.clone()),
        );

        assert!(matches!(
            f.handler.deliver(&f.message).await,
            DeliveryResult::Dead(_)
        ));
        assert!(f.mailer.sent.lock().unwrap().is_empty());
    }
}
