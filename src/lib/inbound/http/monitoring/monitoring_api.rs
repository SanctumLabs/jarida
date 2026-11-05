use crate::inbound::http::monitoring::handlers::{health_check, liveness_check};
use crate::infra::database::postgres_client::HealthCheckPort;
use actix_web::web::get;
use actix_web::{Scope, web};

pub struct MonitoringApi;

impl MonitoringApi {
    /// The monitoring routes, with the datastore `liveness` checks registered as app data.
    ///
    /// Registration and the route share the type parameter `H`, so the `web::Data<H>` the
    /// handler extracts is guaranteed to be registered.
    pub fn scope<H: HealthCheckPort>(health_check: web::Data<H>) -> Scope {
        web::scope("")
            .app_data(health_check)
            .route("health", get().to(health_check::health))
            .route("liveness", get().to(liveness_check::liveness::<H>))
    }
}
