use crate::app::config::email_settings::{EmailProvider, EmailSettings};
use crate::app::config::settings::Settings;
use crate::domain::access::service::AccessService;
use crate::domain::access::values::{InviteExpiry, LoginRateLimit, RefreshTokenLifetime};
use crate::domain::newsletter::service::SubscriptionService;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::infra::clients::http::auth::Auth;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::access_datastore::AccessDatastore;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use crate::outbound::email::email_sender::EmailSender;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;
use crate::outbound::security::argon2_password_hasher::Argon2PasswordHasher;
use crate::outbound::security::jwt_access_tokens::JwtAccessTokens;
use actix_web::{App, HttpServer, dev::Server, web};
use std::net::TcpListener;
use std::time::Duration;
use tracing_actix_web::TracingLogger;

pub struct Application {
    port: u16,
    server: Server,
}

impl Application {
    /// Builds the application from a [`Settings`] object.
    ///
    /// This method:
    /// 1. Initializes the database connection pool.
    /// 2. Binds a [`TcpListener`] to the configured host and port.
    /// 3. Returns a configured [`Application`] instance ready to run.
    ///
    /// # Errors
    /// Returns `std::io::Error` if binding to the address fails.
    pub async fn build(configuration: Settings) -> Result<Self, std::io::Error> {
        let address = format!(
            "{}:{}",
            configuration.application.host, configuration.application.port
        );

        let listener = TcpListener::bind(address)?;

        let port = listener.local_addr()?.port();
        let server = run(listener, &configuration)?;

        Ok(Self { port, server })
    }

    /// Returns the port on which the application is running.
    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn run(self) -> Result<(), std::io::Error> {
        self.server.await
    }
}

/// Configures and starts the [`HttpServer`].
///
/// This is the composition root: the one place where outbound adapters are built and handed to
/// the domain, and where domain services are handed to the inbound adapters.
///
/// # Arguments
/// * `listener`: The pre-bound TCP listener.
/// * `configuration`: Settings for the database the datastores connect to, the email provider and
///   the access service (see [`access_service`]).
fn run(listener: TcpListener, configuration: &Settings) -> Result<Server, std::io::Error> {
    let postgres_client =
        PostgresClient::new(&configuration.database).map_err(std::io::Error::other)?;
    let health_check = web::Data::new(postgres_client.clone());
    let subscription_datastore = SubscriptionDatastore::new(postgres_client.clone());
    let invite_url = configuration
        .auth
        .validated_invite_url()
        .map_err(std::io::Error::other)?;
    let email_sender = email_sender(
        &configuration.email,
        &configuration.application.base_url,
        &invite_url,
    )
    .map_err(std::io::Error::other)?;
    let confirmation_window =
        ConfirmationWindow::from_hours(configuration.subscriptions.confirmation_window_hours)
            .map_err(std::io::Error::other)?;
    let confirmation_request_limit = ConfirmationRequestLimit::new(
        configuration.subscriptions.confirmation_requests_per_period,
        configuration
            .subscriptions
            .confirmation_request_period_minutes,
    )
    .map_err(std::io::Error::other)?;
    // Built once, outside the worker factory, so every worker shares the same service.
    let subscription_service = web::Data::new(SubscriptionService::new(
        subscription_datastore,
        email_sender.clone(),
        confirmation_window,
        confirmation_request_limit,
    ));

    let access_service = web::Data::new(
        access_service(configuration, postgres_client).map_err(std::io::Error::other)?,
    );

    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new(move || {
        App::new()
            .wrap(TracingLogger::default())
            // .wrap(cors_settings.build_cors())
            // .app_data(token_service.clone())
            // .app_data(redis_cache.clone())
            // .app_data(rate_limiter.clone())
            // .wrap(RefreshTokenMiddleware::new())
            .service(api::ApiV1::scope(
                subscription_service.clone(),
                access_service.clone(),
            ))
            .service(monitoring_api::MonitoringApi::scope(health_check.clone()))
        // .service(SwaggerUi::new("/swagger-ui/{_:.*}")
        //     .url("/api-docs/openapi.json", openapi.clone())
        // )
    })
    .listen(listener)?
    .run();

    Ok(server)
}

/// The access service the server and the command line share: Accounts, Sessions and Invites
/// stored through `postgres`, passwords hashed with argon2id, Access Tokens signed with
/// `auth.secret_key`, and Invites sent by the configured `email.provider`.
///
/// # Errors
/// Returns an error if `auth.secret_key` is shorter than 32 bytes,
/// `auth.expiration_in_minutes` is 0, `auth.invite_url` is not an absolute `http` or `https` URL
/// without a fragment, or any other `auth`, `password_hashing` or `email` setting
/// is out of range.
pub fn access_service(
    configuration: &Settings,
    postgres: PostgresClient,
) -> anyhow::Result<
    AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, EmailSender>,
> {
    let auth = &configuration.auth;
    let hashing = &configuration.password_hashing;
    let invites = email_sender(
        &configuration.email,
        &configuration.application.base_url,
        &auth.validated_invite_url()?,
    )?;
    Ok(AccessService::new(
        AccessDatastore::new(postgres),
        Argon2PasswordHasher::new(
            hashing.memory_cost,
            hashing.time_cost,
            hashing.parallelism,
            hashing.max_concurrent()?,
        )?,
        JwtAccessTokens::new(auth.validated_secret()?, auth.access_token_lifetime()?),
        invites,
        LoginRateLimit::new(
            auth.login_failures_per_period,
            auth.login_failure_period_minutes,
        )?,
        InviteExpiry::from_hours(auth.invite_expiry_hours)?,
        RefreshTokenLifetime::from_days(auth.refresh_expiration_in_days)?,
    ))
}

/// Builds the [`EmailSender`] for the configured `email.provider`.
///
/// # Errors
/// Returns an error if the provider is `resend` but `email.resend` is missing, or if its HTTP
/// client cannot be built.
fn email_sender(
    settings: &EmailSettings,
    app_base_url: &str,
    invite_url: &str,
) -> Result<EmailSender, anyhow::Error> {
    match settings.provider {
        EmailProvider::Log => Ok(EmailSender::Log(LogEmailSender::new(
            app_base_url.to_string(),
            invite_url.to_string(),
        ))),
        EmailProvider::Resend => {
            let resend = settings.resend.as_ref().ok_or_else(|| {
                anyhow::anyhow!("email.provider is resend but email.resend is not set")
            })?;
            // `timeout_milliseconds` bounds the whole send, retries included, as it always has.
            let timeout = Duration::from_millis(resend.timeout_milliseconds);
            let http_client = HttpClient::builder(resend.base_url.clone())
                .auth(Auth::Bearer(resend.api_key.clone()))
                .timeout(timeout)
                .total_timeout(timeout)
                .build()?;
            Ok(EmailSender::Resend(ResendEmailSender::new(
                http_client,
                settings.sender.clone(),
                app_base_url.to_string(),
                invite_url.to_string(),
            )))
        }
    }
}
