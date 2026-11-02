use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;

/// Settings specific to the application's network visibility.
#[derive(Debug, Deserialize, Clone)]
pub struct AppSettings {
    /// Application name.
    pub name: String,
    #[serde(deserialize_with = "deserialize_number_from_string")]
    pub port: u16,
    pub host: String,
    /// Where clients reach the application, used to build links such as the confirmation link.
    pub base_url: String,
}
