use serde::Deserialize;

/// How email reaches Subscribers.
#[derive(Debug, Deserialize, Clone)]
pub struct EmailSettings {
    pub provider: EmailProvider,
}

/// The service that delivers email.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EmailProvider {
    /// Log each message instead of sending it. A stand-in until a real provider is chosen.
    Log,
}
