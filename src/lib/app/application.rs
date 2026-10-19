use std::net::TcpListener;
use actix_web::{dev::Server, App, HttpServer};
use crate::app::config::settings::Settings;
use crate::inbound::http::api;
use crate::inbound::http::monitoring::monitoring_api;
use crate::inbound::http::subscriptions::subscriptions_api;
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
            configuration.application.host,
            configuration.application.port);

        let listener = TcpListener::bind(address)?;

        let port = listener.local_addr()?.port();
        let server = run(listener)?;

        Ok(Self {
            port,
            server,
        })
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
/// * **Routes**: Endpoints like `/health_check`.
/// * **State**: Sharing the database pool via [`web::Data`].
///
/// # Arguments
/// * `listener`: The pre-bound TCP listener.
/// * `db_pool`: The shared database connection pool.
fn run(listener: TcpListener) -> Result<Server, std::io::Error> {
    // let db_pool = web::Data::new(db_pool);
    // let openapi = ApiDoc::openapi();

    let server = HttpServer::new( move || {
        App::new()
            // .wrap(cors_settings.build_cors())
            // .wrap(TracingLogger::default())
            // .app_data(db_pool.clone())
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