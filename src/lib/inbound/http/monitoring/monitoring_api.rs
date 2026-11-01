use crate::inbound::http::monitoring::handlers::{health_check, liveness_check};
use actix_web::web::get;
use actix_web::{Scope, web};

pub struct MonitoringApi;

impl MonitoringApi {
    pub fn routes() -> Scope {
        web::scope("")
            .route("health", get().to(health_check::health))
            .route("liveness", get().to(liveness_check::liveness))
    }
}
