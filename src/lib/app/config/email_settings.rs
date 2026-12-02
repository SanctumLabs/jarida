use super::environment::Environment;
use anyhow::bail;
use secrecy::SecretString;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// How email reaches Subscribers.
#[derive(Debug, Deserialize, Clone)]
pub struct EmailSettings {
    pub provider: EmailProvider,
    /// The `From` of every message, for example `Jarida <newsletter@example.com>`.
    pub sender: String,
    /// Required when `provider` is `resend`.
    pub resend: Option<ResendSettings>,
}

impl EmailSettings {
    /// Returns `provider`, or an error naming `email.provider` when it is `log` in production:
    /// the log provider sends nothing, so every outbox row would end delivered with no email
    /// sent, and it writes Confirmation links, token included, to the log.
    pub fn validated_provider(&self, environment: Environment) -> anyhow::Result<EmailProvider> {
        if environment == Environment::Production && self.provider == EmailProvider::Log {
            bail!("email.provider must not be log in production: it sends no email");
        }
        Ok(self.provider)
    }
}

/// The service that delivers email.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EmailProvider {
    /// Log each message instead of sending it, for local development and tests.
    Log,
    /// Send through the Resend HTTP API.
    Resend,
}

/// Settings for the Resend HTTP API.
#[derive(Debug, Deserialize, Clone)]
pub struct ResendSettings {
    pub base_url: String,
    /// Set it with `APP_EMAIL__RESEND__API_KEY`; never commit it.
    pub api_key: SecretString,
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub timeout_milliseconds: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(provider: EmailProvider) -> EmailSettings {
        EmailSettings {
            provider,
            sender: "Jarida <newsletter@example.com>".to_string(),
            resend: None,
        }
    }

    #[test]
    fn production_refuses_the_log_provider() {
        let error = settings(EmailProvider::Log)
            .validated_provider(Environment::Production)
            .unwrap_err()
            .to_string();
        assert!(error.contains("email.provider"), "{error}");
        assert!(error.contains("production"), "{error}");
    }

    #[test]
    fn production_accepts_resend() {
        assert_eq!(
            settings(EmailProvider::Resend)
                .validated_provider(Environment::Production)
                .unwrap(),
            EmailProvider::Resend
        );
    }

    #[test]
    fn other_environments_accept_the_log_provider() {
        for environment in [
            Environment::Local,
            Environment::Docker,
            Environment::Staging,
        ] {
            assert_eq!(
                settings(EmailProvider::Log)
                    .validated_provider(environment)
                    .unwrap(),
                EmailProvider::Log,
                "{environment:?}"
            );
        }
    }
}
