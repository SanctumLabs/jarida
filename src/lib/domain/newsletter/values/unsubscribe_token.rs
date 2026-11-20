use crate::domain::newsletter::entities::id::SubscriptionId;
use std::fmt::{Debug, Formatter};
use thiserror::Error;
use uuid::Uuid;

/// The proof a Subscriber presents to Unsubscribe, which reaches them only in email.
///
/// A token is `<subscription uuid>.<MAC>`. This value checks only the shape: a UUID, a `.`, then a
/// non-empty run of URL-safe characters. Whether the MAC is genuine is for
/// `UnsubscribeTokensPort::verify` to say.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UnsubscribeToken {
    raw: String,
    subscription_id: SubscriptionId,
}

/// Redacted: a token in a log line or a `{:?}` dump would let its reader Unsubscribe.
impl Debug for UnsubscribeToken {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsubscribeToken(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unsubscribe token must be a subscription id, a '.', then a URL-safe signature")]
pub struct UnsubscribeTokenError;

impl UnsubscribeToken {
    /// Parses a token received from outside. The caller already holds the subscription id and
    /// the signature when issuing, so [UnsubscribeToken::from_parts] is the issuing path.
    pub fn parse(raw: &str) -> Result<Self, UnsubscribeTokenError> {
        let (id, mac) = raw.split_once('.').ok_or(UnsubscribeTokenError)?;
        let url_safe = !mac.is_empty()
            && mac
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        // `Uuid::parse_str` also accepts braces, URNs and the simple form; only the hyphenated
        // form is ever issued, and a second spelling of one id would be a second valid token.
        let id_text = id;
        let id = Uuid::parse_str(id).map_err(|_| UnsubscribeTokenError)?;
        if !url_safe || id.hyphenated().to_string() != id_text {
            return Err(UnsubscribeTokenError);
        }
        Ok(Self {
            raw: raw.to_string(),
            subscription_id: SubscriptionId::from(id),
        })
    }

    /// Builds the token for a Subscription from its signature. `mac` must be URL-safe.
    pub fn from_parts(
        subscription_id: SubscriptionId,
        mac: &str,
    ) -> Result<Self, UnsubscribeTokenError> {
        Self::parse(&format!("{}.{mac}", subscription_id.as_uuid().hyphenated()))
    }

    /// The Subscription the token claims to be for; unproven until verified.
    pub fn subscription_id(&self) -> SubscriptionId {
        self.subscription_id
    }

    /// The signature part, after the `.`.
    pub fn mac(&self) -> &str {
        self.raw.split_once('.').map_or("", |(_, mac)| mac)
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_parses_into_its_subscription_id() {
        let id = SubscriptionId::new();
        let raw = format!("{}.abc-DEF_123", id.as_uuid());

        let token = UnsubscribeToken::parse(&raw).unwrap();

        assert_eq!(token.subscription_id(), id);
        assert_eq!(token.as_str(), raw);
        assert_eq!(token.mac(), "abc-DEF_123");
    }

    #[test]
    fn malformed_tokens_are_refused() {
        let id = SubscriptionId::new().as_uuid();
        for raw in [
            String::new(),
            id.to_string(),
            format!("{id}."),
            "not-a-uuid.abc".to_string(),
            ".abc".to_string(),
            format!("{id}.ab c"),
            format!("{id}.ab+c"),
            format!("{id}.ab/c"),
            format!("{id}.ab=c"),
            format!("{id}.ab.c"),
            format!("{}.abc", id.simple()),
            format!("{{{id}}}.abc"),
        ] {
            assert_eq!(
                UnsubscribeToken::parse(&raw),
                Err(UnsubscribeTokenError),
                "{raw}"
            );
        }
    }

    #[test]
    fn debug_hides_the_token() {
        let token =
            UnsubscribeToken::parse(&format!("{}.secretmac", SubscriptionId::new().as_uuid()))
                .unwrap();
        assert!(!format!("{token:?}").contains("secretmac"));
    }
}
