use std::fmt::{Debug, Display, Formatter};
use thiserror::Error;
use uuid::Uuid;

const TOKEN_LENGTH: usize = 32;

/// The secret a Subscriber presents to Confirm their Subscription, proving they received the
/// confirmation request at their Email Address.
///
/// A token is 32 lowercase hexadecimal characters. Generated tokens carry the 122 random bits of a
/// v4 UUID, which come from the operating system's secure random number generator.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ConfirmationToken(String);

/// Redacted: a token in a log line or a `{:?}` dump would let its reader Confirm the Subscription.
impl Debug for ConfirmationToken {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConfirmationToken(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("confirmation token must be {TOKEN_LENGTH} lowercase hexadecimal characters")]
pub struct ConfirmationTokenError;

impl ConfirmationToken {
    /// A fresh, unguessable token for a new Pending Subscription.
    pub fn generate() -> Self {
        Self(Uuid::new_v4().simple().to_string())
    }

    pub fn new(raw: &str) -> Result<Self, ConfirmationTokenError> {
        let well_formed = raw.len() == TOKEN_LENGTH
            && raw
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if well_formed {
            Ok(Self(raw.to_string()))
        } else {
            Err(ConfirmationTokenError)
        }
    }
}

impl AsRef<str> for ConfirmationToken {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for ConfirmationToken {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::ConfirmationToken;
    use claims::{assert_err, assert_ok_eq};

    #[test]
    fn debug_output_does_not_reveal_the_token() {
        let token = ConfirmationToken::generate();
        assert!(!format!("{token:?}").contains(token.as_ref()));
    }

    #[test]
    fn a_generated_token_is_well_formed() {
        let token = ConfirmationToken::generate();
        assert_ok_eq!(ConfirmationToken::new(token.as_ref()), token);
    }

    #[test]
    fn generated_tokens_differ() {
        assert_ne!(ConfirmationToken::generate(), ConfirmationToken::generate());
    }

    #[test]
    fn malformed_tokens_are_rejected() {
        for raw in [
            "",
            "abc123",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcd-f",
        ] {
            assert_err!(ConfirmationToken::new(raw), "{raw}");
        }
    }
}
