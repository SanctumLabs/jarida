use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::access::outbox::AccessOutbox;
use crate::domain::access::ports::outbox_codec::AccessOutboxCodecPort;
use crate::domain::access::values::Reason;
use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::shared::ids::AccountId;

const VERSION: i16 = 1;

/// The stored shape of the access payloads that name only their Account, version 1.
#[derive(Serialize, Deserialize)]
struct AccountV1 {
    account_id: String,
}

/// The stored shape of the access payloads that also carry a Review Reason, version 1.
#[derive(Serialize, Deserialize)]
struct AccountReasonV1 {
    account_id: String,
    reason: String,
}

/// A [`AccessOutboxCodecPort`] that stores payloads as JSON. The kind column says which shape a
/// row holds, so the JSON does not repeat it.
#[derive(Debug, Clone, Default)]
pub struct JsonAccessCodec;

fn encoded<T: Serialize>(dto: &T) -> EncodedPayload {
    EncodedPayload {
        version: VERSION,
        json: serde_json::to_string(dto).expect("plain string fields always serialize"),
    }
}

fn account(account_id: &AccountId) -> EncodedPayload {
    encoded(&AccountV1 {
        account_id: account_id.as_uuid().to_string(),
    })
}

fn account_and_reason(account_id: &AccountId, reason: &Reason) -> EncodedPayload {
    encoded(&AccountReasonV1 {
        account_id: account_id.as_uuid().to_string(),
        reason: reason.as_ref().to_string(),
    })
}

impl AccessOutboxCodecPort for JsonAccessCodec {
    fn encode(&self, payload: &AccessOutbox) -> EncodedPayload {
        match payload {
            AccessOutbox::AdminInvite { account_id }
            | AccessOutbox::PublisherVerification { account_id }
            | AccessOutbox::PublisherAlreadyRegistered { account_id }
            | AccessOutbox::PublisherVerified { account_id }
            | AccessOutbox::PublisherReinstated { account_id } => account(account_id),
            AccessOutbox::PublisherRejected { account_id, reason }
            | AccessOutbox::PublisherSuspended { account_id, reason } => {
                account_and_reason(account_id, reason)
            }
        }
    }

    fn decode(
        &self,
        kind: OutboxKind,
        payload: &EncodedPayload,
    ) -> Result<AccessOutbox, anyhow::Error> {
        if payload.version != VERSION {
            return Err(anyhow!("unknown payload version {}", payload.version));
        }
        let name = kind.as_str();
        match kind {
            OutboxKind::AdminInvite
            | OutboxKind::PublisherVerification
            | OutboxKind::PublisherAlreadyRegistered
            | OutboxKind::PublisherVerified
            | OutboxKind::PublisherReinstated => {
                // A serde error can quote its input, so it is dropped.
                let dto: AccountV1 = serde_json::from_str(&payload.json)
                    .map_err(|_| anyhow!("malformed {name} payload"))?;
                let account_id = parse_account_id(&dto.account_id, name)?;
                Ok(match kind {
                    OutboxKind::AdminInvite => AccessOutbox::AdminInvite { account_id },
                    OutboxKind::PublisherVerification => {
                        AccessOutbox::PublisherVerification { account_id }
                    }
                    OutboxKind::PublisherAlreadyRegistered => {
                        AccessOutbox::PublisherAlreadyRegistered { account_id }
                    }
                    OutboxKind::PublisherVerified => AccessOutbox::PublisherVerified { account_id },
                    _ => AccessOutbox::PublisherReinstated { account_id },
                })
            }
            OutboxKind::PublisherRejected | OutboxKind::PublisherSuspended => {
                let dto: AccountReasonV1 = serde_json::from_str(&payload.json)
                    .map_err(|_| anyhow!("malformed {name} payload"))?;
                let account_id = parse_account_id(&dto.account_id, name)?;
                let reason = Reason::new(&dto.reason)
                    .with_context(|| format!("invalid reason in {name} payload"))?;
                Ok(if kind == OutboxKind::PublisherRejected {
                    AccessOutbox::PublisherRejected { account_id, reason }
                } else {
                    AccessOutbox::PublisherSuspended { account_id, reason }
                })
            }
            OutboxKind::ConfirmationRequest | OutboxKind::NewsletterIssue => {
                Err(anyhow!("{name} is not an access payload kind"))
            }
        }
    }
}

fn parse_account_id(raw: &str, name: &str) -> Result<AccountId, anyhow::Error> {
    Uuid::parse_str(raw)
        .map(AccountId::from)
        .map_err(|_| anyhow!("invalid account_id in {name} payload"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::outbox::values::outbox_payload::OutboxPayload;

    fn every_variant() -> Vec<AccessOutbox> {
        let id = AccountId::new();
        let reason = Reason::new("No public website, so we cannot review it").unwrap();
        vec![
            AccessOutbox::AdminInvite { account_id: id },
            AccessOutbox::PublisherVerification { account_id: id },
            AccessOutbox::PublisherAlreadyRegistered { account_id: id },
            AccessOutbox::PublisherVerified { account_id: id },
            AccessOutbox::PublisherRejected {
                account_id: id,
                reason: reason.clone(),
            },
            AccessOutbox::PublisherSuspended {
                account_id: id,
                reason,
            },
            AccessOutbox::PublisherReinstated { account_id: id },
        ]
    }

    #[test]
    fn every_variant_round_trips() {
        let codec = JsonAccessCodec;
        for original in every_variant() {
            let encoded = codec.encode(&original);
            let decoded = codec.decode(original.kind(), &encoded).unwrap();

            assert_eq!(encoded.version, 1);
            assert_eq!(decoded, original);
        }
    }

    #[test]
    fn a_reason_survives_exactly() {
        let codec = JsonAccessCodec;
        let reason =
            Reason::new("Quotes \"here\", a \\ backslash,\nnewline and ünïcödé ✓").unwrap();
        let original = AccessOutbox::PublisherRejected {
            account_id: AccountId::new(),
            reason: reason.clone(),
        };

        let decoded = codec
            .decode(OutboxKind::PublisherRejected, &codec.encode(&original))
            .unwrap();

        let AccessOutbox::PublisherRejected { reason: back, .. } = decoded else {
            panic!("decoded to another variant");
        };
        assert_eq!(back.as_ref(), reason.as_ref());
    }

    #[test]
    fn the_json_has_the_documented_shape() {
        let id = AccountId::new();
        let codec = JsonAccessCodec;

        let invite: serde_json::Value = serde_json::from_str(
            &codec
                .encode(&AccessOutbox::AdminInvite { account_id: id })
                .json,
        )
        .unwrap();
        assert_eq!(
            invite,
            serde_json::json!({"account_id": id.as_uuid().to_string()})
        );

        let rejected: serde_json::Value = serde_json::from_str(
            &codec
                .encode(&AccessOutbox::PublisherRejected {
                    account_id: id,
                    reason: Reason::new("no website").unwrap(),
                })
                .json,
        )
        .unwrap();
        assert_eq!(
            rejected,
            serde_json::json!({"account_id": id.as_uuid().to_string(), "reason": "no website"})
        );
    }

    #[test]
    fn an_unknown_version_is_an_error() {
        let codec = JsonAccessCodec;
        let original = AccessOutbox::AdminInvite {
            account_id: AccountId::new(),
        };
        let mut encoded = codec.encode(&original);
        encoded.version = 2;

        assert!(codec.decode(OutboxKind::AdminInvite, &encoded).is_err());
    }

    #[test]
    fn a_confirmation_request_is_not_an_access_payload() {
        let codec = JsonAccessCodec;
        let encoded = codec.encode(&AccessOutbox::AdminInvite {
            account_id: AccountId::new(),
        });

        assert!(
            codec
                .decode(OutboxKind::ConfirmationRequest, &encoded)
                .is_err()
        );
    }

    #[test]
    fn a_payload_missing_its_reason_is_an_error() {
        let codec = JsonAccessCodec;
        let encoded = codec.encode(&AccessOutbox::PublisherVerified {
            account_id: AccountId::new(),
        });

        assert!(
            codec
                .decode(OutboxKind::PublisherRejected, &encoded)
                .is_err()
        );
    }

    #[test]
    fn a_malformed_payload_is_an_error_that_does_not_quote_the_payload() {
        let codec = JsonAccessCodec;
        for json in [
            r#"{"account_id":"not-a-uuid","reason":"sekrit"}"#.to_string(),
            format!(r#"{{"account_id":"{}","reason":"   "}}"#, Uuid::new_v4()),
            r#"{"account_id": sekrit"#.to_string(),
        ] {
            let encoded = EncodedPayload { version: 1, json };

            let error = codec
                .decode(OutboxKind::PublisherRejected, &encoded)
                .unwrap_err();

            assert!(!format!("{error:#}").contains("sekrit"));
        }
    }
}
