use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::ports::unsubscribe_tokens::UnsubscribeTokensPort;
use crate::domain::newsletter::values::unsubscribe_token::UnsubscribeToken;
use hmac::{Hmac, KeyInit, Mac};
use secrecy::{ExposeSecret, SecretString};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Domain-separation label the MAC input starts with, so a MAC made for another purpose under the
/// same key never verifies as an Unsubscribe Token. Changing it invalidates every unsubscribe
/// link already sent.
const MAC_LABEL: &[u8] = b"jarida.unsubscribe.v1\0";

/// A SHA-256 MAC in hexadecimal.
const MAC_HEX_LEN: usize = 64;

/// Signs Unsubscribe Tokens with HMAC-SHA256 over [`MAC_LABEL`] followed by the Subscription id
/// bytes. The MAC is written as 64 lowercase hexadecimal characters, which is URL-safe, and no
/// other spelling of it verifies.
#[derive(Clone)]
pub struct HmacUnsubscribeTokens {
    secret: SecretString,
}

/// Redacted: the signing secret must never reach a log line.
impl std::fmt::Debug for HmacUnsubscribeTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HmacUnsubscribeTokens")
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl HmacUnsubscribeTokens {
    pub fn new(secret: SecretString) -> Self {
        Self { secret }
    }

    fn mac_for(&self, subscription_id: &SubscriptionId) -> HmacSha256 {
        // HMAC accepts a key of any length.
        let mut mac =
            <HmacSha256 as KeyInit>::new_from_slice(self.secret.expose_secret().as_bytes())
                .expect("HMAC accepts keys of any length");
        mac.update(MAC_LABEL);
        mac.update(subscription_id.as_uuid().as_bytes());
        mac
    }
}

impl UnsubscribeTokensPort for HmacUnsubscribeTokens {
    fn issue(&self, subscription_id: &SubscriptionId) -> UnsubscribeToken {
        let tag = self.mac_for(subscription_id).finalize().into_bytes();
        let mac: String = tag.iter().map(|byte| format!("{byte:02x}")).collect();
        UnsubscribeToken::from_parts(*subscription_id, &mac)
            .expect("lowercase hexadecimal is URL-safe")
    }

    fn verify(&self, token: &UnsubscribeToken) -> bool {
        let hex = token.mac();
        if hex.len() != MAC_HEX_LEN || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return false;
        }
        let Some(tag) = decode_hex(hex) else {
            return false;
        };
        self.mac_for(&token.subscription_id())
            .verify_slice(&tag)
            .is_ok()
    }
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(secret: &str) -> HmacUnsubscribeTokens {
        HmacUnsubscribeTokens::new(SecretString::from(secret.to_string()))
    }

    fn key() -> String {
        "a-test-unsubscribe-key-of-32-bytes!".to_string()
    }

    #[test]
    fn an_issued_token_verifies() {
        let tokens = tokens(&key());
        let id = SubscriptionId::new();

        let token = tokens.issue(&id);

        assert_eq!(token.subscription_id(), id);
        assert!(tokens.verify(&token));
        assert_eq!(tokens.issue(&id), token);
        assert_eq!(UnsubscribeToken::parse(token.as_str()).unwrap(), token);
    }

    #[test]
    fn a_token_never_verifies_for_another_subscription() {
        let tokens = tokens(&key());
        let id = SubscriptionId::new();
        let other = SubscriptionId::new();
        let genuine = tokens.issue(&id);
        let mac = genuine.mac().to_string();

        let moved = UnsubscribeToken::from_parts(other, &mac).unwrap();
        let truncated = UnsubscribeToken::from_parts(id, &mac[..mac.len() - 2]).unwrap();
        let extended = UnsubscribeToken::from_parts(id, &format!("{mac}0")).unwrap();
        let longer = UnsubscribeToken::from_parts(id, &format!("{mac}00")).unwrap();
        let not_hex = UnsubscribeToken::from_parts(id, "zz").unwrap();
        let empty_tag_like = UnsubscribeToken::from_parts(id, "00").unwrap();
        let uppercase = UnsubscribeToken::from_parts(id, &mac.to_uppercase()).unwrap();

        assert_eq!(mac.len(), 64);
        assert_ne!(mac, mac.to_uppercase(), "the MAC must contain a letter");
        for forged in [
            moved,
            truncated,
            extended,
            longer,
            not_hex,
            empty_tag_like,
            uppercase,
        ] {
            assert!(!tokens.verify(&forged), "{forged:?}");
        }
    }

    #[test]
    fn a_mac_over_the_bare_id_without_the_label_does_not_verify() {
        let tokens = tokens(&key());
        let id = SubscriptionId::new();
        let mut bare = <HmacSha256 as KeyInit>::new_from_slice(key().as_bytes()).unwrap();
        bare.update(id.as_uuid().as_bytes());
        let mac: String = bare
            .finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();

        let unlabelled = UnsubscribeToken::from_parts(id, &mac).unwrap();

        assert!(!tokens.verify(&unlabelled));
    }

    #[test]
    fn a_token_from_another_key_does_not_verify() {
        let id = SubscriptionId::new();
        let token = tokens(&key()).issue(&id);

        assert!(!tokens("another-key-that-is-32-bytes-long!!").verify(&token));
    }

    #[test]
    fn debug_hides_the_secret() {
        let shown = format!("{:?}", tokens("super-secret-signing-key-0123456789"));

        assert!(!shown.contains("super-secret"), "{shown}");
        assert!(shown.contains("<redacted>"));
    }
}
