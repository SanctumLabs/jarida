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

    let settings = configuration_files(&configuration_directory, environment)
        .add_source(
            config::Environment::with_prefix("APP")
                .prefix_separator("_")
                .separator("__"),
        )
        .build()?;

    settings.try_deserialize::<Settings>()
}

/// The YAML layers of the configuration: `base.yaml`, then the environment's own file.
fn configuration_files(
    directory: &std::path::Path,
    environment: Environment,
) -> config::ConfigBuilder<config::builder::DefaultState> {
    config::Config::builder()
        .add_source(config::File::from(directory.join("base.yaml")))
        .add_source(config::File::from(
            directory.join(format!("{}.yaml", environment.as_str())),
        ))
}

#[cfg(test)]
mod tests {
    use super::{Settings, configuration_files};
    use crate::app::config::environment::Environment;
    use secrecy::ExposeSecret;
    use std::path::PathBuf;

    fn directory() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("configuration")
    }

    /// The committed YAML files alone, without `APP_` variables from the test's environment.
    fn load(environment: Environment) -> Result<Settings, config::ConfigError> {
        configuration_files(&directory(), environment)
            .build()?
            .try_deserialize()
    }

    #[test]
    fn production_refuses_to_load_without_a_database_password() {
        let error = configuration_files(&directory(), Environment::Production)
            // The other secrets production takes from APP_ variables, so the database password is
            // the only field missing and the error names it.
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<Settings>()
            .unwrap_err();

        assert!(error.to_string().contains("password"), "{error}");
    }

    #[test]
    fn local_and_docker_carry_the_development_database_password() {
        for environment in [Environment::Local, Environment::Docker] {
            let settings = load(environment).unwrap();
            assert_eq!(settings.database.username, "jarida_app");
            assert_eq!(
                settings.database.password.expose_secret(),
                "jarida-app-pass"
            );
        }
    }
}
