use crate::domain::outbox::ports::message_tokens::{DerivedToken, MessageTokensPort};
use crate::domain::outbox::values::ids::OutboxMessageId;
use hmac::{Hmac, KeyInit, Mac};
use secrecy::{ExposeSecret, SecretString};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Domain-separation label the MAC input starts with, so a MAC made for another purpose under the
/// same key never equals a derived token. Changing it changes every token derived from a message
/// id, so links already emailed stop working.
const MAC_LABEL: &[u8] = b"jarida.outbox-token.v1\0";

/// Derives tokens with HMAC-SHA256 over [`MAC_LABEL`] followed by the outbox message id bytes.
/// The MAC is written as 64 lowercase hexadecimal characters, the spelling `InviteToken` and
/// `VerificationToken` accept.
#[derive(Clone)]
pub struct HmacMessageTokens {
    secret: SecretString,
}

/// Redacted: the key must never reach a log line.
impl std::fmt::Debug for HmacMessageTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HmacMessageTokens")
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl HmacMessageTokens {
    pub fn new(secret: SecretString) -> Self {
        Self { secret }
    }
}

impl MessageTokensPort for HmacMessageTokens {
    fn derive(&self, id: &OutboxMessageId) -> DerivedToken {
        // HMAC accepts a key of any length.
        let mut mac =
            <HmacSha256 as KeyInit>::new_from_slice(self.secret.expose_secret().as_bytes())
                .expect("HMAC accepts keys of any length");
        mac.update(MAC_LABEL);
        mac.update(id.as_uuid().as_bytes());
        let tag = mac.finalize().into_bytes();
        DerivedToken::new(tag.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::access::values::{InviteToken, VerificationToken};

    fn tokens(secret: &str) -> HmacMessageTokens {
        HmacMessageTokens::new(SecretString::from(secret.to_string()))
    }

    fn key() -> &'static str {
        "a-test-outbox-token-key-of-32-bytes!"
    }

    #[test]
    fn the_same_id_derives_the_same_token() {
        let id = OutboxMessageId::new();

        assert_eq!(tokens(key()).derive(&id), tokens(key()).derive(&id));
    }

    #[test]
    fn different_ids_derive_different_tokens() {
        let tokens = tokens(key());

        assert_ne!(
            tokens.derive(&OutboxMessageId::new()),
            tokens.derive(&OutboxMessageId::new())
        );
    }

    #[test]
    fn a_derived_token_is_a_valid_invite_and_verification_token() {
        let token = tokens(key()).derive(&OutboxMessageId::new());

        assert!(InviteToken::new(token.as_str()).is_ok());
        assert!(VerificationToken::new(token.as_str()).is_ok());
    }

    #[test]
    fn a_different_key_derives_a_different_token() {
        let id = OutboxMessageId::new();

        assert_ne!(
            tokens(key()).derive(&id),
            tokens("another-key-that-is-32-bytes-long!!").derive(&id)
        );
    }

    #[test]
    fn a_mac_over_the_bare_id_without_the_label_is_not_the_token() {
        let id = OutboxMessageId::new();
        let mut bare = <HmacSha256 as KeyInit>::new_from_slice(key().as_bytes()).unwrap();
        bare.update(id.as_uuid().as_bytes());
        let mac: String = bare
            .finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();

        assert_ne!(tokens(key()).derive(&id).as_str(), mac);
    }

    #[test]
    fn the_debug_output_hides_the_key_and_the_token() {
        let tokens = tokens("super-secret-signing-key-0123456789");
        let token = tokens.derive(&OutboxMessageId::new());

        let shown = format!("{tokens:?} {token:?}");

        assert!(!shown.contains("super-secret"), "{shown}");
        assert!(!shown.contains(token.as_str()), "{shown}");
        assert!(shown.contains("<redacted>"));
    }
}
