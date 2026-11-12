use crate::app::config::app_settings::AppSettings;
use crate::app::config::auth_settings::AuthSettings;
use crate::app::config::cors_settings::CorsSettings;
use crate::app::config::database_settings::DatabaseSettings;
use crate::app::config::email_settings::EmailSettings;
use crate::app::config::environment::Environment;
use crate::app::config::password_hashing_settings::PasswordHashingSettings;
use crate::app::config::subscription_settings::SubscriptionSettings;
use crate::app::config::telemetry_settings::TelemetrySettings;
use serde::Deserialize;

/// Top-level application settings.
///
/// This struct aggregates all configuration sub-sections. It is typically
/// loaded once at application startup and shared via state.
#[derive(Debug, Deserialize, Clone)]
pub struct Settings {
    pub application: AppSettings,
    pub auth: AuthSettings,
    pub password_hashing: PasswordHashingSettings,
    pub database: DatabaseSettings,
    pub cors: CorsSettings,
    pub email: EmailSettings,
    pub subscriptions: SubscriptionSettings,
    pub telemetry: TelemetrySettings,
}

/// Loads the application configuration from multiple sources.
///
/// ### Priority Hierarchy (Last one wins):
/// 1. **Base Configuration**: `configuration/base.yaml` (default values).
/// 2. **Environment File**: `configuration/{local|production}.yaml`.
/// 3. **Environment Variables**: Prefixed with `APP_` (e.g., `APP_DATABASE__PASSWORD`).
///
/// # Errors
/// Returns [`config::ConfigError`] if files are missing or fields fail to deserialize.
pub fn get_configuration() -> Result<Settings, config::ConfigError> {
    let base_path = std::env::current_dir().expect("Failed to determine the current directory");

    let configuration_directory = base_path.join("configuration");

    let environment: Environment = std::env::var("APP_ENVIRONMENT")
        .unwrap_or_else(|_| "local".into())
        .try_into()
        .expect("Failed to parse APP_ENVIRONMENT.");

    let environment_filename = format!("{}.yaml", environment.as_str());

    let settings = config::Config::builder()
        .add_source(config::File::from(
            configuration_directory.join("base.yaml"),
        ))
        .add_source(config::File::from(
            configuration_directory.join(environment_filename),
        ))
        .add_source(
            config::Environment::with_prefix("APP")
                .prefix_separator("_")
                .separator("__"),
        )
        .build()?;

    settings.try_deserialize::<Settings>()
}
