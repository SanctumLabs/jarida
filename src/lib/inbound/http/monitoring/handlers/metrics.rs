use crate::domain::outbox::ports::outbox_stats::OutboxStatsPort;
use crate::domain::outbox::values::outbox_stats::{LaneStats, OutboxStats};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{FromRequest, HttpRequest, HttpResponse, web};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// The Prometheus text exposition format.
const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The bearer token `/metrics` asks for, or none when it is turned off.
#[derive(Debug, Clone)]
pub struct MetricsToken(Option<SecretString>);

impl MetricsToken {
    pub fn new(token: Option<SecretString>) -> Self {
        Self(token)
    }
}

/// Whether two tokens are the same. Digests are compared rather than the tokens, so the time it
/// takes says nothing about how much of a guess was right.
fn same(expected: &SecretString, given: &BearerToken) -> bool {
    Sha256::digest(expected.expose_secret()) == Sha256::digest(given.as_str())
}

/// The outbox figures in the Prometheus text format, read from the database at each call.
///
/// `404` when no token is configured, and `401` unless the request carries it.
pub async fn metrics<O: OutboxStatsPort>(
    request: HttpRequest,
    token: web::Data<MetricsToken>,
    outbox: web::Data<O>,
) -> Result<HttpResponse, ApiError> {
    let Some(expected) = &token.0 else {
        return Err(ApiError::NotFound("metrics are not enabled".to_string()));
    };
    let given = BearerToken::extract(&request).await?;
    if !same(expected, &given) {
        return Err(ApiError::Unauthorized("invalid metrics token".to_string()));
    }
    let stats = outbox
        .stats()
        .await
        .map_err(|e| ApiError::ServiceUnavailable(format!("{e:#}")))?;

    Ok(HttpResponse::Ok()
        .content_type(CONTENT_TYPE)
        .body(render(&stats)))
}

/// One gauge: its name, its help text and the figure it shows.
type Gauge = (&'static str, &'static str, fn(&LaneStats) -> i64);

const GAUGES: [Gauge; 6] = [
    (
        "jarida_outbox_pending",
        "Outbox messages not finished.",
        |lane| lane.pending as i64,
    ),
    (
        "jarida_outbox_retrying",
        "Pending outbox messages with a failed attempt.",
        |lane| lane.retrying as i64,
    ),
    (
        "jarida_outbox_oldest_due_seconds",
        "How long the longest-due outbox message has waited for a relay.",
        |lane| lane.oldest_due.num_seconds(),
    ),
    (
        "jarida_outbox_oldest_pending_seconds",
        "The age of the oldest pending outbox message.",
        |lane| lane.oldest_pending.num_seconds(),
    ),
    (
        "jarida_outbox_dead",
        "Dead outbox messages still kept.",
        |lane| lane.dead as i64,
    ),
    (
        "jarida_outbox_dead_last_hour",
        "Outbox messages that died in the last hour.",
        |lane| lane.dead_last_hour as i64,
    ),
];

fn render(stats: &OutboxStats) -> String {
    let mut text = String::new();
    for (name, help, figure) in GAUGES {
        // Writing to a String cannot fail.
        let _ = writeln!(text, "# HELP {name} {help}\n# TYPE {name} gauge");
        for (lane, figures) in stats.lanes() {
            let _ = writeln!(text, "{name}{{lane=\"{lane}\"}} {}", figure(figures));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbound::http::monitoring::monitoring_api::MonitoringApi;
    use crate::infra::database::postgres_client::HealthCheckPort;
    use actix_web::{App, test};
    use chrono::TimeDelta;

    const TOKEN: &str = "a-metrics-token-of-at-least-32-bytes";

    #[derive(Clone)]
    struct NoHealthCheck;

    impl HealthCheckPort for NoHealthCheck {
        async fn health_check(&self) -> Result<(), anyhow::Error> {
            unimplemented!()
        }
    }

    #[derive(Clone)]
    struct StubOutbox(Option<OutboxStats>);

    impl OutboxStatsPort for StubOutbox {
        async fn stats(&self) -> Result<OutboxStats, anyhow::Error> {
            self.0.ok_or_else(|| anyhow::anyhow!("connection refused"))
        }
    }

    async fn get_metrics(
        stats: Option<OutboxStats>,
        token: Option<&str>,
        authorization: Option<&str>,
    ) -> (u16, String) {
        let app = test::init_service(App::new().service(MonitoringApi::scope(
            web::Data::new(NoHealthCheck),
            web::Data::new(StubOutbox(stats)),
            web::Data::new(MetricsToken::new(token.map(SecretString::from))),
        )))
        .await;
        let mut request = test::TestRequest::get().uri("/metrics");
        if let Some(authorization) = authorization {
            request = request.insert_header(("Authorization", authorization));
        }
        let response = test::call_service(&app, request.to_request()).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[actix_web::test]
    async fn the_figures_are_shown_per_lane() {
        let stats = OutboxStats {
            transactional: LaneStats {
                pending: 3,
                retrying: 2,
                oldest_due: TimeDelta::seconds(41),
                oldest_pending: TimeDelta::seconds(900),
                dead: 7,
                dead_last_hour: 1,
            },
            bulk: LaneStats {
                pending: 50_000,
                ..Default::default()
            },
        };

        let (status, body) =
            get_metrics(Some(stats), Some(TOKEN), Some(&format!("Bearer {TOKEN}"))).await;

        assert_eq!(status, 200);
        for line in [
            "# TYPE jarida_outbox_pending gauge",
            "jarida_outbox_pending{lane=\"transactional\"} 3",
            "jarida_outbox_pending{lane=\"bulk\"} 50000",
            "jarida_outbox_retrying{lane=\"transactional\"} 2",
            "jarida_outbox_oldest_due_seconds{lane=\"transactional\"} 41",
            "jarida_outbox_oldest_pending_seconds{lane=\"transactional\"} 900",
            "jarida_outbox_dead{lane=\"transactional\"} 7",
            "jarida_outbox_dead_last_hour{lane=\"transactional\"} 1",
        ] {
            assert!(body.lines().any(|l| l == line), "{line} not in:\n{body}");
        }
    }

    #[actix_web::test]
    async fn a_missing_or_wrong_token_is_401() {
        for authorization in [None, Some("Bearer wrong"), Some(TOKEN)] {
            let (status, body) =
                get_metrics(Some(OutboxStats::default()), Some(TOKEN), authorization).await;
            assert_eq!(status, 401, "{authorization:?}");
            assert!(!body.contains("jarida_outbox"), "{body}");
        }
    }

    #[actix_web::test]
    async fn without_a_configured_token_there_are_no_metrics() {
        let (status, _) =
            get_metrics(Some(OutboxStats::default()), None, Some("Bearer anything")).await;
        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn an_unreachable_database_is_503_without_its_cause() {
        let (status, body) = get_metrics(None, Some(TOKEN), Some(&format!("Bearer {TOKEN}"))).await;
        assert_eq!(status, 503);
        assert!(!body.contains("connection refused"), "{body}");
    }
}
