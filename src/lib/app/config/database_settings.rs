use serde::Deserialize;
use serde_aux::field_attributes::deserialize_number_from_string;
use secrecy::{SecretString, ExposeSecret};
use sqlx::postgres::PgConnectOptions;
use sqlx::postgres::PgSslMode;


#[derive(Deserialize, Clone, Debug)]
pub struct DatabaseSettings {
    pub username: String,
    pub password: SecretString,
    #[serde(deserialize_with= "deserialize_number_from_string")]
    pub host: String,
    pub port: u16,
    pub database_name: String,
    /// If true, forces an SSL connection; otherwise, attempts it but allows fallback.
    pub require_ssl: bool,
}

impl DatabaseSettings {
    /// Maps the internal configuration into [`PgConnectOptions`] for `sqlx`.
    ///
    /// This handles the conversion of SSL modes and secret exposure
    /// required for the Postgres driver.
    pub fn connect_options(&self) -> PgConnectOptions {
        let ssl_mode = if self.require_ssl {
            PgSslMode::Require
        } else {
            PgSslMode::Prefer
        };

        PgConnectOptions::new()
            .host(&self.host)
            .username(&self.username)
            .password(self.password.expose_secret())
            .port(self.port)
            .ssl_mode(ssl_mode)
            .database(&self.database_name)
    }
}
