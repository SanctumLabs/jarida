use crate::app::config::database_settings::DatabaseSettings;
use crate::app::config::settings::Settings;
use crate::domain::newsletter::service::SubscriptionService;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::outbound::clients::postgres_client::PostgresClient;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use actix_web::{App, HttpServer, dev::Server, web};
use std::net::TcpListener;
// use tracing_actix_web::TracingLogger;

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
        let server = run(listener, &configuration.database)?;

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
/// This is where the Actix-web application is defined, including:
/// * **Middleware**: [`TracingLogger`] for structured logging.
/// * **Routes**: Endpoints like `/health`.
/// * **State**: Sharing the database pool via [`web::Data`].
///
/// # Arguments
/// * `listener`: The pre-bound TCP listener.
/// * `db_pool`: The shared database connection pool.
fn run(listener: TcpListener, configuration: &DatabaseSettings) -> Result<Server, std::io::Error> {
    let postgres_client = PostgresClient::new(configuration).unwrap();
    let subscription_datastore = SubscriptionDatastore::new(postgres_client.clone());
    let subscription_service = SubscriptionService::new(subscription_datastore.clone());

    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new(move || {
        App::new()
            // .wrap(cors_settings.build_cors())
            // .wrap(TracingLogger::default())
            .app_data(postgres_client.clone())
            .app_data(subscription_datastore.clone())
            .app_data(web::Data::new(subscription_service.clone()))
            // .app_data(token_service.clone())
            // .app_data(redis_cache.clone())
            // .app_data(rate_limiter.clone())
            // .wrap(RefreshTokenMiddleware::new())
            .service(api::ApiV1::routes())
            .service(monitoring_api::MonitoringApi::routes())
        // .service(SwaggerUi::new("/swagger-ui/{_:.*}")
        //     .url("/api-docs/openapi.json", openapi.clone())
        // )
    })
    .listen(listener)?
    .run();

    Ok(server)
}
