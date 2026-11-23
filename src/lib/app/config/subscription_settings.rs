use super::environment::Environment;
use super::validation::{validate_secret, validate_token_url};
use secrecy::SecretString;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Rules for Subscriptions.
#[derive(Debug, Deserialize, Clone)]
pub struct SubscriptionSettings {
    /// How long a Pending Subscription can wait to be Confirmed before it is Expired.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_window_hours: u32,
    /// How many Confirmation Requests a Subscriber can be sent per period.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_requests_per_period: u32,
    /// The rolling period of the Confirmation Request Limit.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub confirmation_request_period_minutes: u32,
    /// Signs Unsubscribe Tokens. Has no default; set it with
    /// `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY`. Rotating it invalidates every unsubscribe link
    /// already sent.
    pub unsubscribe_secret_key: SecretString,
    /// The page where a Subscriber confirms they want to Unsubscribe; the token is appended to it
    /// as a query parameter. An absolute `http` or `https` URL with no fragment, `https` in
    /// production; production sets it
    /// with `APP_SUBSCRIPTIONS__UNSUBSCRIBE_URL`.
    pub unsubscribe_url: String,
}

impl SubscriptionSettings {
    /// Returns the Unsubscribe Token signing secret, or an error when it is shorter than 32 bytes.
    pub fn validated_unsubscribe_secret(&self) -> anyhow::Result<SecretString> {
        validate_secret(
            "subscriptions.unsubscribe_secret_key",
            &self.unsubscribe_secret_key,
        )
    }

    /// Returns `unsubscribe_url`, or an error when it is not an absolute `http` or `https` URL,
    /// or has a fragment, which would swallow the token appended after it. In production it must
    /// be `https`.
    pub fn validated_unsubscribe_url(&self, environment: Environment) -> anyhow::Result<String> {
        validate_token_url(
            environment,
            "subscriptions.unsubscribe_url",
            &self.unsubscribe_url,
            "https://example.com/unsubscribe",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    fn settings(secret: &str, url: &str) -> SubscriptionSettings {
        SubscriptionSettings {
            confirmation_window_hours: 24,
            confirmation_requests_per_period: 3,
            confirmation_request_period_minutes: 60,
            unsubscribe_secret_key: SecretString::from(secret.to_string()),
            unsubscribe_url: url.to_string(),
        }
    }

    #[test]
    fn a_short_unsubscribe_secret_is_refused() {
        let err = settings(&"a".repeat(31), "https://example.com/unsubscribe")
            .validated_unsubscribe_secret()
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "subscriptions.unsubscribe_secret_key must be at least 32 bytes"
        );
    }

    #[test]
    fn a_32_byte_unsubscribe_secret_is_accepted() {
        let secret = settings(&"a".repeat(32), "https://example.com/unsubscribe")
            .validated_unsubscribe_secret()
            .unwrap();
        assert_eq!(secret.expose_secret().len(), 32);
    }

    #[test]
    fn production_refuses_an_http_unsubscribe_url() {
        let err = settings(&"a".repeat(32), "http://example.com/unsubscribe")
            .validated_unsubscribe_url(Environment::Production)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "subscriptions.unsubscribe_url must use https in production"
        );
    }

    #[test]
    fn production_accepts_an_https_unsubscribe_url() {
        let url = "https://example.com/unsubscribe";
        assert_eq!(
            settings(&"a".repeat(32), url)
                .validated_unsubscribe_url(Environment::Production)
                .unwrap(),
            url
        );
    }

    #[test]
    fn local_and_docker_accept_an_http_unsubscribe_url() {
        let url = "http://127.0.0.1:8900/docs/unsubscribe";
        for environment in [Environment::Local, Environment::Docker] {
            assert_eq!(
                settings(&"a".repeat(32), url)
                    .validated_unsubscribe_url(environment)
                    .unwrap(),
                url
            );
        }
    }

    #[test]
    fn the_unsubscribe_url_must_be_absolute_without_fragment() {
        let secret = "a".repeat(32);
        for url in [
            "https://example.com/unsubscribe",
            "http://127.0.0.1:8900/docs/unsubscribe",
        ] {
            assert_eq!(
                settings(&secret, url)
                    .validated_unsubscribe_url(Environment::Local)
                    .unwrap(),
                url
            );
        }
        for url in [
            "",
            "/unsubscribe",
            "example.com/unsubscribe",
            "ftp://example.com/u",
        ] {
            let err = settings(&secret, url)
                .validated_unsubscribe_url(Environment::Local)
                .unwrap_err();
            assert!(
                err.to_string().starts_with(
                    "subscriptions.unsubscribe_url must be an absolute http or https URL"
                ),
                "{url}: {err}"
            );
        }
        let err = settings(&secret, "https://example.com/unsubscribe#now")
            .validated_unsubscribe_url(Environment::Local)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "subscriptions.unsubscribe_url must not have a fragment: the token is appended as a query parameter"
        );
    }
}
