use crate::app::config::app_settings::AppSettings;
use crate::app::config::auth_settings::AuthSettings;
use crate::app::config::cors_settings::CorsSettings;
use crate::app::config::database_settings::DatabaseSettings;
use crate::app::config::email_settings::EmailSettings;
use crate::app::config::environment::Environment;
use crate::app::config::newsletter_settings::NewsletterSettings;
use crate::app::config::outbox_settings::OutboxSettings;
use crate::app::config::password_hashing_settings::PasswordHashingSettings;
use crate::app::config::publisher_settings::PublisherSettings;
use crate::app::config::storage_settings::StorageSettings;
use crate::app::config::subscription_settings::SubscriptionSettings;
use crate::app::config::telemetry_settings::TelemetrySettings;
use serde::Deserialize;

/// Top-level application settings.
///
/// This struct aggregates all configuration sub-sections. It is typically
/// loaded once at application startup and shared via state.
#[derive(Debug, Deserialize, Clone)]
pub struct Settings {
    /// The environment the settings were loaded for. `configuration_files` sets it from
    /// `APP_ENVIRONMENT`, so it is never absent and cannot be left to a default.
    pub environment: Environment,
    pub application: AppSettings,
    pub auth: AuthSettings,
    pub password_hashing: PasswordHashingSettings,
    pub database: DatabaseSettings,
    pub cors: CorsSettings,
    pub email: EmailSettings,
    pub newsletters: NewsletterSettings,
    pub outbox: OutboxSettings,
    pub publishers: PublisherSettings,
    pub storage: StorageSettings,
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
        .set_override("environment", environment.as_str())
        .expect("a string is a valid override value")
}

#[cfg(test)]
mod tests {
    use super::{Settings, configuration_files};
    use crate::app::config::environment::Environment;
    use crate::app::config::publisher_settings::ClientIpHeader;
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
    fn every_environment_gives_newsletters_a_thirty_day_restore_window() {
        for environment in [Environment::Local, Environment::Docker] {
            let settings = load(environment).unwrap();
            assert_eq!(settings.newsletters.restore_window_days, 30);
            assert!(settings.newsletters.restore_window().is_ok());
        }
    }

    #[test]
    fn local_and_docker_carry_the_unsubscribe_settings() {
        for environment in [Environment::Local, Environment::Docker] {
            let settings = load(environment).unwrap();
            let subscriptions = settings.subscriptions.clone();
            assert!(subscriptions.validated_unsubscribe_secret().is_ok());
            assert_eq!(
                subscriptions
                    .validated_unsubscribe_url(settings.environment)
                    .unwrap(),
                "http://127.0.0.1:8900/docs/unsubscribe"
            );
        }
    }

    #[test]
    fn local_and_docker_carry_a_token_key_and_production_does_not() {
        for environment in [Environment::Local, Environment::Docker] {
            let settings = load(environment).unwrap();
            assert!(settings.outbox.validated_token_key().is_ok());
        }
        let production = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE).unwrap();
        let error = production.outbox.validated_token_key().unwrap_err();
        assert!(
            error.to_string().contains("APP_OUTBOX__TOKEN_KEY"),
            "{error}"
        );
    }

    /// Production's YAML with every secret and URL overridden, so only a field a test overrides
    /// again can be wrong.
    fn load_production(
        unsubscribe_url: &str,
        invite_url: &str,
    ) -> Result<Settings, config::ConfigError> {
        configuration_files(&directory(), Environment::Production)
            .set_override("database.password", "p")?
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")?
            .set_override("auth.invite_url", invite_url)?
            .set_override(
                "subscriptions.unsubscribe_secret_key",
                "a-production-unsubscribe-key-of-32-bytes",
            )?
            .set_override("subscriptions.unsubscribe_url", unsubscribe_url)?
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)?
            .set_override("email.resend.api_key", "a-resend-api-key")?
            .set_override("storage.access_key_id", "a-storage-access-key-id")?
            .set_override("storage.secret_access_key", "a-storage-secret-key")?
            .set_override("storage.cdn_base_url", "https://cdn.example.com/media")?
            .build()?
            .try_deserialize()
    }

    const HTTPS_UNSUBSCRIBE: &str = "https://example.com/unsubscribe";
    const HTTPS_INVITE: &str = "https://admin.example.com/invite";
    const HTTPS_VERIFICATION: &str = "https://example.com/verify-email";

    #[test]
    fn settings_carry_the_environment_they_were_loaded_for() {
        assert_eq!(
            load(Environment::Local).unwrap().environment,
            Environment::Local
        );
        assert_eq!(
            load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE)
                .unwrap()
                .environment,
            Environment::Production
        );
    }

    #[test]
    fn production_refuses_an_http_unsubscribe_url() {
        let settings = load_production("http://example.com/unsubscribe", HTTPS_INVITE).unwrap();
        let err = settings
            .subscriptions
            .validated_unsubscribe_url(settings.environment)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "subscriptions.unsubscribe_url must use https in production"
        );
    }

    #[test]
    fn production_accepts_an_https_unsubscribe_url() {
        let settings = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE).unwrap();
        assert_eq!(
            settings
                .subscriptions
                .validated_unsubscribe_url(settings.environment)
                .unwrap(),
            HTTPS_UNSUBSCRIBE
        );
    }

    #[test]
    fn production_refuses_an_http_invite_url() {
        let settings =
            load_production(HTTPS_UNSUBSCRIBE, "http://admin.example.com/invite").unwrap();
        let err = settings
            .auth
            .validated_invite_url(settings.environment)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "auth.invite_url must use https in production"
        );
    }

    #[test]
    fn production_refuses_the_http_invite_url_it_inherits_from_base() {
        // base.yaml's invite_url is the local development address; production must override it.
        let settings = configuration_files(&directory(), Environment::Production)
            .set_override("database.password", "p")
            .unwrap()
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)
            .unwrap()
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_secret_key",
                "a-production-unsubscribe-key-of-32-bytes",
            )
            .unwrap()
            .set_override("subscriptions.unsubscribe_url", HTTPS_UNSUBSCRIBE)
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .set_override("storage.access_key_id", "a-storage-access-key-id")
            .unwrap()
            .set_override("storage.secret_access_key", "a-storage-secret-key")
            .unwrap()
            .set_override("storage.cdn_base_url", "https://cdn.example.com/media")
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<Settings>()
            .unwrap();
        assert!(
            settings
                .auth
                .validated_invite_url(settings.environment)
                .is_err()
        );
    }

    #[test]
    fn production_accepts_an_https_invite_url() {
        let settings = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE).unwrap();
        assert_eq!(
            settings
                .auth
                .validated_invite_url(settings.environment)
                .unwrap(),
            HTTPS_INVITE
        );
    }

    #[test]
    fn local_and_docker_accept_their_http_token_urls() {
        for environment in [Environment::Local, Environment::Docker] {
            let settings = load(environment).unwrap();
            assert!(
                settings
                    .subscriptions
                    .validated_unsubscribe_url(settings.environment)
                    .is_ok()
            );
            assert!(
                settings
                    .auth
                    .validated_invite_url(settings.environment)
                    .is_ok()
            );
            assert_eq!(
                settings
                    .publishers
                    .validated_verification_url(settings.environment)
                    .unwrap(),
                "http://127.0.0.1:8900/docs/verify-email"
            );
        }
    }

    #[test]
    fn every_environment_caps_pending_publisher_emails_at_64() {
        for environment in [Environment::Local, Environment::Docker] {
            let email = load(environment).unwrap().email;
            assert_eq!(email.max_pending_sends().unwrap().get(), 64);
        }
        let email = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE)
            .unwrap()
            .email;
        assert_eq!(email.max_pending_sends().unwrap().get(), 64);
    }

    #[test]
    fn every_environment_gives_publishers_the_default_verification_rules() {
        for environment in [Environment::Local, Environment::Docker] {
            let publishers = load(environment).unwrap().publishers;
            assert_eq!(publishers.verification_expiry_hours, 24);
            assert_eq!(publishers.verification_requests_per_period, 3);
            assert_eq!(publishers.verification_request_period_minutes, 60);
            assert_eq!(publishers.max_pending_sign_ups, 32);
            assert_eq!(publishers.max_unreviewed_newsletters().unwrap().get(), 3);
            assert_eq!(publishers.sign_up_requests_per_ip, 10);
            assert_eq!(publishers.sign_up_ip_period_minutes, 60);
            assert_eq!(publishers.client_ip_header, ClientIpHeader::None);
            assert_eq!(publishers.trusted_proxy_hops().unwrap().get(), 1);
            assert_eq!(publishers.max_sign_up_clients().unwrap().get(), 100_000);
            assert!(publishers.verification_expiry().is_ok());
            assert!(publishers.verification_request_limit().is_ok());
        }
        let publishers = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE)
            .unwrap()
            .publishers;
        assert_eq!(publishers.verification_expiry_hours, 24);
    }

    #[test]
    fn production_refuses_an_http_verification_url() {
        let settings = configuration_files(&directory(), Environment::Production)
            .set_override(
                "publishers.verification_url",
                "http://example.com/verify-email",
            )
            .unwrap()
            .build()
            .unwrap()
            .get::<crate::app::config::publisher_settings::PublisherSettings>("publishers")
            .unwrap();
        let err = settings
            .validated_verification_url(Environment::Production)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "publishers.verification_url must use https in production"
        );
    }

    #[test]
    fn production_accepts_an_https_verification_url() {
        let settings = load_production(HTTPS_UNSUBSCRIBE, HTTPS_INVITE).unwrap();
        assert_eq!(
            settings
                .publishers
                .validated_verification_url(settings.environment)
                .unwrap(),
            HTTPS_VERIFICATION
        );
    }

    #[test]
    fn production_refuses_to_load_without_a_verification_url() {
        // base.yaml has no verification_url and production.yaml sets none, so production must
        // set APP_PUBLISHERS__VERIFICATION_URL.
        let error = configuration_files(&directory(), Environment::Production)
            .build()
            .unwrap()
            .get::<crate::app::config::publisher_settings::PublisherSettings>("publishers")
            .unwrap_err();

        assert!(error.to_string().contains("verification_url"), "{error}");
    }

    #[test]
    fn production_refuses_to_load_without_an_unsubscribe_secret() {
        let error = configuration_files(&directory(), Environment::Production)
            .set_override("database.password", "p")
            .unwrap()
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)
            .unwrap()
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .set_override("storage.access_key_id", "a-storage-access-key-id")
            .unwrap()
            .set_override("storage.secret_access_key", "a-storage-secret-key")
            .unwrap()
            .set_override("storage.cdn_base_url", "https://cdn.example.com/media")
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_url",
                "https://example.com/unsubscribe",
            )
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<Settings>()
            .unwrap_err();

        assert!(
            error.to_string().contains("unsubscribe_secret_key"),
            "{error}"
        );
    }

    #[test]
    fn production_refuses_to_load_without_an_unsubscribe_url() {
        let error = configuration_files(&directory(), Environment::Production)
            .set_override("database.password", "p")
            .unwrap()
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)
            .unwrap()
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_secret_key",
                "a-production-unsubscribe-key-of-32-bytes",
            )
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .set_override("storage.access_key_id", "a-storage-access-key-id")
            .unwrap()
            .set_override("storage.secret_access_key", "a-storage-secret-key")
            .unwrap()
            .set_override("storage.cdn_base_url", "https://cdn.example.com/media")
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<Settings>()
            .unwrap_err();

        assert!(error.to_string().contains("unsubscribe_url"), "{error}");
    }

    #[test]
    fn production_refuses_to_load_without_a_database_password() {
        let error = configuration_files(&directory(), Environment::Production)
            // The other secrets production takes from APP_ variables, so the database password is
            // the only field missing and the error names it.
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)
            .unwrap()
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_secret_key",
                "a-production-unsubscribe-key-of-32-bytes",
            )
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_url",
                "https://example.com/unsubscribe",
            )
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .set_override("storage.access_key_id", "a-storage-access-key-id")
            .unwrap()
            .set_override("storage.secret_access_key", "a-storage-secret-key")
            .unwrap()
            .set_override("storage.cdn_base_url", "https://cdn.example.com/media")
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

    #[test]
    fn local_and_docker_point_storage_at_minio() {
        for (environment, endpoint) in [
            (Environment::Local, "http://127.0.0.1:9000"),
            (Environment::Docker, "http://minio:9000"),
        ] {
            let storage = load(environment).unwrap().storage;
            assert_eq!(storage.endpoint.as_deref(), Some(endpoint));
            assert_eq!(storage.bucket, "jarida-media");
            assert!(storage.force_path_style);
            assert_eq!(storage.upload_expiry_minutes, 15);
            assert_eq!(storage.access_key_id.expose_secret(), "minioadmin");
            assert_eq!(storage.secret_access_key.expose_secret(), "minioadmin");
            assert_eq!(
                storage.validated_cdn_base_url().unwrap(),
                "http://127.0.0.1:9000/jarida-media"
            );
        }
    }

    #[test]
    fn production_storage_has_no_endpoint_and_no_default_credentials() {
        let error = configuration_files(&directory(), Environment::Production)
            .set_override("database.password", "p")
            .unwrap()
            .set_override("publishers.verification_url", HTTPS_VERIFICATION)
            .unwrap()
            .set_override("auth.secret_key", "a-production-signing-key-of-32-bytes")
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_secret_key",
                "a-production-unsubscribe-key-of-32-bytes",
            )
            .unwrap()
            .set_override(
                "subscriptions.unsubscribe_url",
                "https://example.com/unsubscribe",
            )
            .unwrap()
            .set_override("email.resend.api_key", "a-resend-api-key")
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<Settings>()
            .unwrap_err();

        assert!(error.to_string().contains("access_key_id"), "{error}");
    }
}
