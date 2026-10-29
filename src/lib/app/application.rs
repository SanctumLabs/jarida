use crate::app::config::database_settings::DatabaseSettings;
use crate::app::config::settings::Settings;
use crate::domain::newsletter::service::SubscriptionService;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::outbound::clients::postgres_client::PostgresClient;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use actix_web::{App, HttpServer, dev::Server, web};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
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
        let connection_pool = get_connection_pool(&configuration.database);

        let port = listener.local_addr()?.port();
        let server = run(listener, connection_pool)?;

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

/// Creates a [`PgPool`] with "lazy" connection logic.
///
/// Lazy connections do not attempt to connect until the pool is first used,
/// allowing the application to start even if the database is momentarily unavailable.
pub fn get_connection_pool(configuration: &DatabaseSettings) -> PgPool {
    PgPoolOptions::new().connect_lazy_with(configuration.connect_options())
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
fn run(listener: TcpListener, database_pool: PgPool) -> Result<Server, std::io::Error> {
    let db_pool = web::Data::new(database_pool.clone());
    let postgres_client = PostgresClient::from_pool(database_pool);
    let subscription_datastore = SubscriptionDatastore::new(postgres_client.clone());
    let subscription_service = SubscriptionService::new(subscription_datastore.clone());

    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new(move || {
        App::new()
            // .wrap(cors_settings.build_cors())
            // .wrap(TracingLogger::default())
            .app_data(db_pool.clone())
            .app_data(postgres_client.clone())
            .app_data(subscription_datastore.clone())
            .app_data(subscription_service.clone())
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
