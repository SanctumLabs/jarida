use crate::inbound::http::responses::api_error::ApiError;
use crate::infra::database::postgres_client::HealthCheckPort;
use actix_web::{HttpResponse, web};

/// Reports whether the application is live: it can still reach the datastore `H` checks.
pub async fn liveness<H: HealthCheckPort>(
    health_check: web::Data<H>,
) -> Result<HttpResponse, ApiError> {
    health_check
        .health_check()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("{e:#}")))?;

    Ok(HttpResponse::Ok().finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbound::http::monitoring::monitoring_api::MonitoringApi;
    use actix_web::{App, test};

    /// Stub adapter for [HealthCheckPort] that answers every check the same way.
    #[derive(Debug, Clone)]
    enum StubHealthCheck {
        Healthy,
        Unreachable,
    }

    impl HealthCheckPort for StubHealthCheck {
        async fn health_check(&self) -> Result<(), anyhow::Error> {
            match self {
                StubHealthCheck::Healthy => Ok(()),
                StubHealthCheck::Unreachable => Err(anyhow::anyhow!("connection refused")),
            }
        }
    }

    async fn get_liveness(health_check: StubHealthCheck) -> (u16, String) {
        let app = test::init_service(
            App::new().service(MonitoringApi::scope(web::Data::new(health_check))),
        )
        .await;
        let request = test::TestRequest::get().uri("/liveness").to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[actix_web::test]
    async fn a_reachable_database_returns_200() {
        let (status, _) = get_liveness(StubHealthCheck::Healthy).await;
        assert_eq!(status, 200);
    }

    #[actix_web::test]
    async fn an_unreachable_database_returns_503_without_its_cause() {
        let (status, body) = get_liveness(StubHealthCheck::Unreachable).await;

        assert_eq!(status, 503);
        assert!(!body.contains("connection refused"), "{body}");
    }
}
