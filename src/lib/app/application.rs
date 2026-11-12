use crate::app::config::email_settings::{EmailProvider, EmailSettings};
use crate::app::config::settings::Settings;
use crate::domain::newsletter::service::SubscriptionService;
use crate::domain::newsletter::values::confirmation_request_limit::ConfirmationRequestLimit;
use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::infra::clients::http::auth::Auth;
use crate::infra::clients::http::http_client::HttpClient;
use crate::infra::database::postgres_client::PostgresClient;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use crate::outbound::email::email_sender::EmailSender;
use crate::outbound::email::log_email_sender::LogEmailSender;
use crate::outbound::email::resend_email_sender::ResendEmailSender;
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
/// * `configuration`: Settings for the database the datastores connect to and the email provider.
fn run(listener: TcpListener, configuration: &Settings) -> Result<Server, std::io::Error> {
    let postgres_client =
        PostgresClient::new(&configuration.database).map_err(std::io::Error::other)?;
    let health_check = web::Data::new(postgres_client.clone());
    let subscription_datastore = SubscriptionDatastore::new(postgres_client);
    let email_sender = email_sender(
        &configuration.email,
        &configuration.application.base_url,
        &configuration.auth.invite_url,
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
        email_sender,
        confirmation_window,
        confirmation_request_limit,
    ));

    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new(move || {
        App::new()
            .wrap(TracingLogger::default())
            // .wrap(cors_settings.build_cors())
            // .app_data(token_service.clone())
            // .app_data(redis_cache.clone())
            // .app_data(rate_limiter.clone())
            // .wrap(RefreshTokenMiddleware::new())
            .service(api::ApiV1::scope(subscription_service.clone()))
            .service(monitoring_api::MonitoringApi::scope(health_check.clone()))
        // .service(SwaggerUi::new("/swagger-ui/{_:.*}")
        //     .url("/api-docs/openapi.json", openapi.clone())
        // )
    })
    .listen(listener)?
    .run();

    Ok(server)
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
