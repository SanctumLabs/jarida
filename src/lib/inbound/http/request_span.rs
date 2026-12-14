//! The root span of every HTTP request, as `tracing-actix-web`'s default builds it, except that
//! credentials in the query string are redacted from `http.target`.
//!
//! Confirmation links (`/subscriptions/confirm?token=`) and one-click Unsubscribe
//! (`/subscriptions/unsubscribe/one-click?token=`) carry a token in the URL. Whoever holds one can
//! Confirm or Unsubscribe, so it must not reach the logs. The default builder records the whole
//! path and query, and the Bunyan layer writes a span's fields when it opens, so recording a
//! redacted value afterwards would be too late: the span is built here with it from the start.

use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::{Error, HttpMessage};
use tracing::Span;
use tracing::field::Empty;
use tracing_actix_web::{DefaultRootSpanBuilder, RequestId, RootSpanBuilder};

/// What replaces a redacted value.
const REDACTED: &str = "[REDACTED]";

/// Builds the root span with a redacted `http.target`. Responses are recorded as by
/// [`DefaultRootSpanBuilder`].
pub struct RedactingRootSpanBuilder;

impl RootSpanBuilder for RedactingRootSpanBuilder {
    fn on_request_start(request: &ServiceRequest) -> Span {
        let user_agent = request
            .headers()
            .get("User-Agent")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let route = request.match_pattern().unwrap_or_else(|| "default".into());
        let method = request.method().as_str().to_string();
        let connection = request.connection_info().clone();
        let request_id = request.extensions().get::<RequestId>().copied();
        let target = redact_target(
            request
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or(""),
        );
        tracing::info_span!(
            "HTTP request",
            http.method = %method,
            http.route = %route,
            http.flavor = ?request.version(),
            http.scheme = %connection.scheme(),
            http.host = %connection.host(),
            http.client_ip = %connection.realip_remote_addr().unwrap_or(""),
            http.user_agent = %user_agent,
            http.target = %target,
            http.status_code = Empty,
            otel.name = %format!("{method} {route}"),
            otel.kind = "server",
            otel.status_code = Empty,
            request_id = %request_id.map(|id| id.to_string()).unwrap_or_default(),
            exception.message = Empty,
            exception.details = Empty,
        )
    }

    fn on_request_end<B: MessageBody>(span: Span, outcome: &Result<ServiceResponse<B>, Error>) {
        DefaultRootSpanBuilder::on_request_end(span, outcome);
    }
}

/// `target` (a path and query) with the value of every query parameter whose name contains
/// `token` (any case) replaced by `[REDACTED]`. Everything else is kept as sent. A name is
/// decoded before it is checked, as the query extractors decode it, so `t%6Fken` is caught.
fn redact_target(target: &str) -> String {
    let Some((path, query)) = target.split_once('?') else {
        return target.to_string();
    };
    let query = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, _)) if decode_name(name).to_lowercase().contains("token") => {
                format!("{name}={REDACTED}")
            }
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&");
    format!("{path}?{query}")
}

/// A query parameter name as `application/x-www-form-urlencoded` decodes it: `+` is a space and
/// `%XX` a byte. A malformed escape is kept as written, as the extractors keep it.
fn decode_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => decoded.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        decoded.push(byte);
                        i += 2;
                    }
                    None => decoded.push(b'%'),
                }
            }
            byte => decoded.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{RedactingRootSpanBuilder, redact_target};
    use crate::infra::telemetry::logging::get_logger_subscriber;
    use actix_web::{App, HttpResponse, web};
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing_actix_web::TracingLogger;
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Captured {
        type Writer = Captured;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// Through the real logging stack (Bunyan, which writes a span's fields when it opens),
    /// a request with a token in its URL is logged without it.
    #[actix_web::test]
    async fn a_request_is_logged_without_its_token() {
        let captured = Captured::default();
        let subscriber =
            get_logger_subscriber("test".to_string(), "info".to_string(), captured.clone());
        let _guard = tracing::subscriber::set_default(subscriber);
        let app = actix_web::test::init_service(
            App::new()
                .wrap(TracingLogger::<RedactingRootSpanBuilder>::new())
                .route("/confirm", web::get().to(HttpResponse::Ok)),
        )
        .await;

        let response = actix_web::test::call_service(
            &app,
            actix_web::test::TestRequest::get()
                .uri("/confirm?token=s3cret-value&page=2")
                .to_request(),
        )
        .await;

        assert_eq!(response.status().as_u16(), 200);
        let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
        assert!(
            logged.contains("/confirm?token=[REDACTED]&page=2"),
            "{logged}"
        );
        assert!(!logged.contains("s3cret-value"), "{logged}");
    }

    #[test]
    fn redacts_every_token_parameter_and_keeps_the_rest() {
        assert_eq!(
            redact_target("/api/v1/subscriptions/confirm?token=abc.def"),
            "/api/v1/subscriptions/confirm?token=[REDACTED]"
        );
        assert_eq!(
            redact_target("/x?page=2&Token=s3cret&reset_token=t&per_page=5"),
            "/x?page=2&Token=[REDACTED]&reset_token=[REDACTED]&per_page=5"
        );
    }

    #[test]
    fn an_encoded_name_is_decoded_before_it_is_checked() {
        assert_eq!(
            redact_target("/confirm?t%6Fken=s3cret&%54OKEN=x&a%2Btoken=y"),
            "/confirm?t%6Fken=[REDACTED]&%54OKEN=[REDACTED]&a%2Btoken=[REDACTED]"
        );
        assert_eq!(redact_target("/x?to%ken=1&p%="), "/x?to%ken=1&p%=");
    }

    #[test]
    fn leaves_a_target_without_a_token_alone() {
        for target in ["/health", "/x?", "/x?page=2", "/x?flag", ""] {
            assert_eq!(redact_target(target), target);
        }
    }
}
