use std::fmt::{Debug, Formatter};

/// The short-lived bearer credential an Account presents on each request. Its format (a signed
/// JWT) is an outbound concern, so the domain treats it as an opaque string.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

/// Redacted: a token in a log line would let its reader act as the Account until it expires.
impl Debug for AccessToken {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

impl AccessToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }
}

impl AsRef<str> for AccessToken {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// An [`AccessToken`] together with how long it stays valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedAccessToken {
    pub token: AccessToken,
    pub expires_in_seconds: u64,
}

#[cfg(test)]
mod tests {
    use super::AccessToken;

    #[test]
    fn debug_does_not_reveal_the_token() {
        let token = AccessToken::new("eyJhbGciOi.payload.signature".to_string());
        assert!(!format!("{token:?}").contains("eyJ"));
        assert_eq!(token.as_ref(), "eyJhbGciOi.payload.signature");
    }
}
