use anyhow::bail;
use chrono::TimeDelta;
use reqwest::Url;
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
    /// The page where an invitee accepts their Invite; the token is appended to it as a query
    /// parameter. An absolute `http` or `https` URL with no fragment; production sets it with
    /// `APP_AUTH__INVITE_URL`.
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

    /// Returns `invite_url`, or an error when it is not an absolute `http` or `https` URL, or has
    /// a fragment, which would swallow the token appended after it.
    pub fn validated_invite_url(&self) -> anyhow::Result<String> {
        const EXPECTED: &str = "auth.invite_url must be an absolute http or https URL";
        let url = match Url::parse(&self.invite_url) {
            Ok(url) => url,
            Err(e) => bail!("{EXPECTED}, such as https://admin.example.com/invite: {e}"),
        };
        if !matches!(url.scheme(), "http" | "https") {
            bail!("{EXPECTED}, not {}", url.scheme());
        }
        if url.fragment().is_some() {
            bail!(
                "auth.invite_url must not have a fragment: the token is appended as a query parameter"
            );
        }
        Ok(self.invite_url.clone())
    }

    /// Returns the Access Token lifetime, or an error when it is under a minute: a lifetime of
    /// 0 would issue Access Tokens that have already expired.
    pub fn access_token_lifetime(&self) -> anyhow::Result<TimeDelta> {
        if self.expiration_in_minutes < 1 {
            bail!("auth.expiration_in_minutes must be at least 1");
        }
        Ok(TimeDelta::minutes(i64::from(self.expiration_in_minutes)))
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
    fn an_access_token_lifetime_of_0_minutes_is_refused() {
        let mut settings = settings_with_secret(&"a".repeat(32));
        settings.expiration_in_minutes = 0;

        let err = settings.access_token_lifetime().unwrap_err();
        assert_eq!(
            err.to_string(),
            "auth.expiration_in_minutes must be at least 1"
        );
    }

    #[test]
    fn the_access_token_lifetime_is_in_minutes() {
        let settings = settings_with_secret(&"a".repeat(32));

        assert_eq!(
            settings.access_token_lifetime().unwrap(),
            TimeDelta::minutes(15)
        );
    }

    fn settings_with_invite_url(invite_url: &str) -> AuthSettings {
        AuthSettings {
            invite_url: invite_url.to_string(),
            ..settings_with_secret(&"a".repeat(32))
        }
    }

    #[test]
    fn an_absolute_http_or_https_invite_url_is_accepted() {
        for url in [
            "https://admin.example.com/invite",
            "http://127.0.0.1:8900/docs/invite",
            "https://admin.example.com/invite?lang=en",
        ] {
            assert_eq!(
                settings_with_invite_url(url)
                    .validated_invite_url()
                    .unwrap(),
                url
            );
        }
    }

    #[test]
    fn an_invite_url_that_is_not_an_absolute_http_url_is_refused() {
        for url in [
            "",
            "/docs/invite",
            "admin.example.com/invite",
            "ftp://example.com/invite",
        ] {
            let err = settings_with_invite_url(url)
                .validated_invite_url()
                .unwrap_err();
            assert!(
                err.to_string()
                    .starts_with("auth.invite_url must be an absolute http or https URL"),
                "{url}: {err}"
            );
        }
    }

    #[test]
    fn an_invite_url_with_a_fragment_is_refused() {
        let err = settings_with_invite_url("https://admin.example.com/invite#accept")
            .validated_invite_url()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "auth.invite_url must not have a fragment: the token is appended as a query parameter"
        );
    }

    #[test]
    fn a_32_byte_secret_is_accepted() {
        let secret = settings_with_secret(&"a".repeat(32))
            .validated_secret()
            .unwrap();
        assert_eq!(secret.expose_secret().len(), 32);
    }
}
