//! What the access context asks the outbox to deliver.

use uuid::Uuid;

use crate::domain::access::values::Reason;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::outbox::values::outbox_payload::OutboxPayload;
use crate::domain::shared::ids::AccountId;

/// A message the access context owes. The subject of each is the Account it is about; the email
/// address and the tokens are loaded or derived at send time, never stored in the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessOutbox {
    /// The Invite of an Admin Account.
    AdminInvite {
        account_id: AccountId,
    },
    /// The email that proves an Unverified Publisher owns their Email Address.
    PublisherVerification {
        account_id: AccountId,
    },
    /// Someone tried to sign up with the Email Address of an existing Account.
    PublisherAlreadyRegistered {
        account_id: AccountId,
    },
    PublisherVerified {
        account_id: AccountId,
    },
    PublisherRejected {
        account_id: AccountId,
        reason: Reason,
    },
    PublisherSuspended {
        account_id: AccountId,
        reason: Reason,
    },
    PublisherReinstated {
        account_id: AccountId,
    },
}

impl AccessOutbox {
    pub fn account_id(&self) -> AccountId {
        match self {
            AccessOutbox::AdminInvite { account_id }
            | AccessOutbox::PublisherVerification { account_id }
            | AccessOutbox::PublisherAlreadyRegistered { account_id }
            | AccessOutbox::PublisherVerified { account_id }
            | AccessOutbox::PublisherRejected { account_id, .. }
            | AccessOutbox::PublisherSuspended { account_id, .. }
            | AccessOutbox::PublisherReinstated { account_id } => *account_id,
        }
    }
}

impl OutboxPayload for AccessOutbox {
    fn kind(&self) -> OutboxKind {
        match self {
            AccessOutbox::AdminInvite { .. } => OutboxKind::AdminInvite,
            AccessOutbox::PublisherVerification { .. } => OutboxKind::PublisherVerification,
            AccessOutbox::PublisherAlreadyRegistered { .. } => {
                OutboxKind::PublisherAlreadyRegistered
            }
            AccessOutbox::PublisherVerified { .. } => OutboxKind::PublisherVerified,
            AccessOutbox::PublisherRejected { .. } => OutboxKind::PublisherRejected,
            AccessOutbox::PublisherSuspended { .. } => OutboxKind::PublisherSuspended,
            AccessOutbox::PublisherReinstated { .. } => OutboxKind::PublisherReinstated,
        }
    }

    fn subject_id(&self) -> Uuid {
        self.account_id().as_uuid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_variant_is_about_its_account_and_has_its_kind() {
        let id = AccountId::new();
        let reason = Reason::new("no website").unwrap();
        let cases = [
            (
                AccessOutbox::AdminInvite { account_id: id },
                OutboxKind::AdminInvite,
            ),
            (
                AccessOutbox::PublisherVerification { account_id: id },
                OutboxKind::PublisherVerification,
            ),
            (
                AccessOutbox::PublisherAlreadyRegistered { account_id: id },
                OutboxKind::PublisherAlreadyRegistered,
            ),
            (
                AccessOutbox::PublisherVerified { account_id: id },
                OutboxKind::PublisherVerified,
            ),
            (
                AccessOutbox::PublisherRejected {
                    account_id: id,
                    reason: reason.clone(),
                },
                OutboxKind::PublisherRejected,
            ),
            (
                AccessOutbox::PublisherSuspended {
                    account_id: id,
                    reason,
                },
                OutboxKind::PublisherSuspended,
            ),
            (
                AccessOutbox::PublisherReinstated { account_id: id },
                OutboxKind::PublisherReinstated,
            ),
        ];

        for (payload, kind) in cases {
            assert_eq!(payload.kind(), kind);
            assert_eq!(payload.subject_id(), id.as_uuid());
        }
    }
}
