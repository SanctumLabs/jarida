use serde::Deserialize;

/// Settings specific to the application's network visibility.
#[derive(Debug, Deserialize, Clone)]
pub struct AppSettings {
    #[serde(deserialize_with= "deserialize_number_from_string")]
    pub port: u16,
    pub host: String
}
