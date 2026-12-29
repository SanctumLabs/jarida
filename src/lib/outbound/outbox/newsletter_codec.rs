use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::newsletter::entities::id::{IssueId, SubscriptionId};
use crate::domain::newsletter::outbox::NewsletterOutbox;
use crate::domain::newsletter::ports::outbox_codec::NewsletterOutboxCodecPort;
use crate::domain::newsletter::values::confirmation_token::ConfirmationToken;
use crate::domain::outbox::values::encoded_payload::EncodedPayload;
use crate::domain::outbox::values::outbox_kind::OutboxKind;

const VERSION: i16 = 1;

/// The stored shape of a Confirmation Request, version 1.
#[derive(Serialize, Deserialize)]
struct ConfirmationRequestV1 {
    subscription_id: String,
    token: String,
}

/// The stored shape of an Issue Email, version 1.
#[derive(Serialize, Deserialize)]
struct IssueEmailV1 {
    issue_id: String,
    subscription_id: String,
}

/// A [`NewsletterOutboxCodecPort`] that stores payloads as JSON.
#[derive(Debug, Clone, Default)]
pub struct JsonNewsletterCodec;

impl NewsletterOutboxCodecPort for JsonNewsletterCodec {
    fn encode(&self, payload: &NewsletterOutbox) -> EncodedPayload {
        match payload {
            NewsletterOutbox::ConfirmationRequest {
                subscription_id,
                token,
            } => {
                let dto = ConfirmationRequestV1 {
                    subscription_id: subscription_id.as_uuid().to_string(),
                    token: token.to_string(),
                };
                EncodedPayload {
                    version: VERSION,
                    json: serde_json::to_string(&dto).expect("two plain fields always serialize"),
                }
            }
            NewsletterOutbox::IssueEmail {
                issue_id,
                subscription_id,
            } => {
                let dto = IssueEmailV1 {
                    issue_id: issue_id.as_uuid().to_string(),
                    subscription_id: subscription_id.as_uuid().to_string(),
                };
                EncodedPayload {
                    version: VERSION,
                    json: serde_json::to_string(&dto).expect("two plain fields always serialize"),
                }
            }
        }
    }

    fn decode(
        &self,
        kind: OutboxKind,
        payload: &EncodedPayload,
    ) -> Result<NewsletterOutbox, anyhow::Error> {
        if payload.version != VERSION {
            return Err(anyhow!("unknown payload version {}", payload.version));
        }
        match kind {
            OutboxKind::ConfirmationRequest => {
                // The serde error can quote the input, which holds the token, so it is dropped.
                let dto: ConfirmationRequestV1 = serde_json::from_str(&payload.json)
                    .map_err(|_| anyhow!("malformed confirmation_request payload"))?;
                let subscription_id = Uuid::parse_str(&dto.subscription_id).map_err(|_| {
                    anyhow!("invalid subscription_id in confirmation_request payload")
                })?;
                let token = ConfirmationToken::new(&dto.token)
                    .context("invalid token in confirmation_request payload")?;
                Ok(NewsletterOutbox::ConfirmationRequest {
                    subscription_id: SubscriptionId::from(subscription_id),
                    token,
                })
            }
            OutboxKind::NewsletterIssue => {
                let dto: IssueEmailV1 = serde_json::from_str(&payload.json)
                    .map_err(|_| anyhow!("malformed newsletter_issue payload"))?;
                let issue_id = Uuid::parse_str(&dto.issue_id)
                    .map_err(|_| anyhow!("invalid issue_id in newsletter_issue payload"))?;
                let subscription_id = Uuid::parse_str(&dto.subscription_id)
                    .map_err(|_| anyhow!("invalid subscription_id in newsletter_issue payload"))?;
                Ok(NewsletterOutbox::IssueEmail {
                    issue_id: IssueId::from(issue_id),
                    subscription_id: SubscriptionId::from(subscription_id),
                })
            }
            other => Err(anyhow!(
                "{} is not a newsletter payload kind",
                other.as_str()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> NewsletterOutbox {
        NewsletterOutbox::ConfirmationRequest {
            subscription_id: SubscriptionId::new(),
            token: ConfirmationToken::generate(),
        }
    }

    #[test]
    fn a_confirmation_request_round_trips() {
        let codec = JsonNewsletterCodec;
        let original = request();

        let encoded = codec.encode(&original);
        let decoded = codec
            .decode(OutboxKind::ConfirmationRequest, &encoded)
            .unwrap();

        assert_eq!(encoded.version, 1);
        assert_eq!(decoded, original);
    }

    #[test]
    fn the_json_has_the_documented_shape() {
        let NewsletterOutbox::ConfirmationRequest {
            subscription_id,
            token,
        } = request()
        else {
            unreachable!()
        };
        let encoded = JsonNewsletterCodec.encode(&NewsletterOutbox::ConfirmationRequest {
            subscription_id,
            token: token.clone(),
        });

        let json: serde_json::Value = serde_json::from_str(&encoded.json).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "subscription_id": subscription_id.as_uuid().to_string(),
                "token": token.to_string(),
            })
        );
    }

    #[test]
    fn an_unknown_version_is_an_error() {
        let codec = JsonNewsletterCodec;
        let mut encoded = codec.encode(&request());
        encoded.version = 2;

        assert!(
            codec
                .decode(OutboxKind::ConfirmationRequest, &encoded)
                .is_err()
        );
    }

    #[test]
    fn a_payload_of_another_kind_is_an_error() {
        let codec = JsonNewsletterCodec;
        let encoded = codec.encode(&request());

        assert!(codec.decode(OutboxKind::AdminInvite, &encoded).is_err());
    }

    #[test]
    fn a_malformed_payload_is_an_error_that_does_not_quote_the_token() {
        let codec = JsonNewsletterCodec;
        let encoded = EncodedPayload {
            version: 1,
            json: r#"{"subscription_id":"not-a-uuid","token":"sekrit"}"#.into(),
        };

        let error = codec
            .decode(OutboxKind::ConfirmationRequest, &encoded)
            .unwrap_err();
        assert!(!format!("{error:#}").contains("sekrit"));

        let bad_token = EncodedPayload {
            version: 1,
            json: format!(
                r#"{{"subscription_id":"{}","token":"sekrit"}}"#,
                uuid::Uuid::new_v4()
            ),
        };
        let error = codec
            .decode(OutboxKind::ConfirmationRequest, &bad_token)
            .unwrap_err();
        assert!(!format!("{error:#}").contains("sekrit"));
    }

    #[test]
    fn an_issue_email_round_trips_with_the_documented_shape() {
        let original = NewsletterOutbox::IssueEmail {
            issue_id: IssueId::new(),
            subscription_id: SubscriptionId::new(),
        };
        let encoded = JsonNewsletterCodec.encode(&original);

        let json: serde_json::Value = serde_json::from_str(&encoded.json).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 2);
        assert_eq!(
            JsonNewsletterCodec
                .decode(OutboxKind::NewsletterIssue, &encoded)
                .unwrap(),
            original
        );
        assert!(
            JsonNewsletterCodec
                .decode(OutboxKind::ConfirmationRequest, &encoded)
                .is_err()
        );
    }
}
