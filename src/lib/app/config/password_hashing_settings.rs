use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Argon2id cost parameters for Admin passwords.
#[derive(Debug, Deserialize, Clone)]
pub struct PasswordHashingSettings {
    /// Memory in KiB.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub memory_cost: u32,
    /// Iterations.
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub time_cost: u32,
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub parallelism: u32,
}
