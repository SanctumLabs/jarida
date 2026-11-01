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
