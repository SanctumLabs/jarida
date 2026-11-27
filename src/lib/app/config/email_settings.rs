use secrecy::SecretString;
use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use std::num::NonZeroUsize;

/// How email reaches Subscribers.
#[derive(Debug, Deserialize, Clone)]
pub struct EmailSettings {
    pub provider: EmailProvider,
    /// The `From` of every message, for example `Jarida <newsletter@example.com>`.
    pub sender: String,
    /// Required when `provider` is `resend`.
    pub resend: Option<ResendSettings>,
    /// How many Publisher emails may be in delivery at once. They are sent after the request
    /// that caused them has answered; one made while this many are still being delivered is
    /// dropped and logged, never waited for. At least 1.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub max_pending_sends: u32,
}

impl EmailSettings {
    /// How many Publisher emails may be in delivery at once.
    ///
    /// # Errors
    /// Returns an error if `max_pending_sends` is 0.
    pub fn max_pending_sends(&self) -> anyhow::Result<NonZeroUsize> {
        usize::try_from(self.max_pending_sends)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| anyhow::anyhow!("email.max_pending_sends must be at least 1"))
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

    fn settings(max_pending_sends: u32) -> EmailSettings {
        EmailSettings {
            provider: EmailProvider::Log,
            sender: "Jarida <newsletter@example.com>".to_string(),
            resend: None,
            max_pending_sends,
        }
    }

    #[test]
    fn at_least_one_publisher_email_may_be_pending() {
        for capacity in [1, 64] {
            assert_eq!(
                settings(capacity).max_pending_sends().unwrap().get(),
                capacity as usize
            );
        }
        let err = settings(0).max_pending_sends().unwrap_err();
        assert_eq!(
            err.to_string(),
            "email.max_pending_sends must be at least 1"
        );
    }
}
