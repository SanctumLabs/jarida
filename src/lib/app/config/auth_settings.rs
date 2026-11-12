use anyhow::bail;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

const MIN_SECRET_BYTES: usize = 32;

/// How Admin sessions and invites behave.
#[derive(Debug, Deserialize, Clone)]
pub struct AuthSettings {
    /// Signs Access Tokens. Has no default; set it with `APP_AUTH__SECRET_KEY`.
    pub secret_key: SecretString,
    /// Lifetime of an Access Token.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub expiration_in_minutes: u32,
    /// Sliding lifetime of a Refresh Token.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub refresh_expiration_in_days: u32,
    /// How long an Invite can wait to be accepted.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub invite_expiry_hours: u32,
    /// The page where an invitee accepts their Invite; the token is appended to it.
    pub invite_url: String,
    /// How many failed logins an email address can have per period.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub login_failures_per_period: u32,
    /// The rolling period of the login failure limit.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub login_failure_period_minutes: u32,
}

impl AuthSettings {
    /// Returns the signing secret, or an error when it is shorter than 32 bytes.
    pub fn validated_secret(&self) -> anyhow::Result<SecretString> {
        let secret = self.secret_key.expose_secret();
        if secret.len() < MIN_SECRET_BYTES {
            bail!("auth.secret_key must be at least {MIN_SECRET_BYTES} bytes");
        }
        Ok(self.secret_key.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_with_secret(secret: &str) -> AuthSettings {
        AuthSettings {
            secret_key: SecretString::from(secret.to_string()),
            expiration_in_minutes: 15,
            refresh_expiration_in_days: 7,
            invite_expiry_hours: 72,
            invite_url: "http://127.0.0.1:8900/docs/invite".into(),
            login_failures_per_period: 5,
            login_failure_period_minutes: 15,
        }
    }

    #[test]
    fn a_short_secret_is_refused() {
        let err = settings_with_secret(&"a".repeat(31))
            .validated_secret()
            .unwrap_err();
        assert_eq!(err.to_string(), "auth.secret_key must be at least 32 bytes");
    }

    #[test]
    fn a_32_byte_secret_is_accepted() {
        let secret = settings_with_secret(&"a".repeat(32))
            .validated_secret()
            .unwrap();
        assert_eq!(secret.expose_secret().len(), 32);
    }
}
