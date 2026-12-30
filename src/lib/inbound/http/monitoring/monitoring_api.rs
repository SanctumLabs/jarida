use crate::domain::outbox::ports::outbox_stats::OutboxStatsPort;
use crate::inbound::http::monitoring::handlers::metrics::MetricsToken;
use crate::inbound::http::monitoring::handlers::{health_check, liveness_check, metrics};
use crate::infra::database::postgres_client::HealthCheckPort;
use actix_web::web::get;
use actix_web::{Scope, web};

pub struct MonitoringApi;

impl MonitoringApi {
    /// The monitoring routes, with the datastore `liveness` checks, the outbox figures `metrics`
    /// shows and the token it asks for registered as app data.
    ///
    /// Registration and the routes share the type parameters `H` and `O`, so every `web::Data` a
    /// handler extracts is guaranteed to be registered.
    pub fn scope<H: HealthCheckPort, O: OutboxStatsPort>(
        health_check: web::Data<H>,
        outbox: web::Data<O>,
        metrics_token: web::Data<MetricsToken>,
    ) -> Scope {
        web::scope("")
            .app_data(health_check)
            .app_data(outbox)
            .app_data(metrics_token)
            .route("health", get().to(health_check::health))
            .route("liveness", get().to(liveness_check::liveness::<H>))
            .route("metrics", get().to(metrics::metrics::<O>))
    }
}
