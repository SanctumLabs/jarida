//! Generic HTTP client: JSON bodies, auth, per-request headers, a request timeout
//! and connection pool settings.
use super::auth::Auth;
use super::breaker::{CircuitBreaker, CircuitBreakerPolicy, Permit, counts_as_failure};
use super::budget::RetryBudget;
use super::error::{HttpError, MAX_ERROR_BODY_BYTES, truncated_body};
use super::pool::PoolPolicy;
use super::request::RequestOptions;
use super::response::HttpResponse;
use super::retry::{
    Failure, RetryAfter, RetryPolicy, backoff, retry_after, retry_after_seconds, should_retry,
};
use bytes::Bytes;
use reqwest::header::{
    AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER,
};
use secrecy::ExposeSecret;
use serde::Serialize;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_MAX_RESPONSE_BYTES: usize = 1 << 20;
/// A retry needs at least this much of the total deadline left after its wait (or the
/// per-attempt timeout, if that is shorter). Less would only time out on our side.
const MIN_ATTEMPT_TIME: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy)]
enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    fn as_reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Put => reqwest::Method::PUT,
            Self::Patch => reqwest::Method::PATCH,
            Self::Delete => reqwest::Method::DELETE,
        }
    }

    /// Repeating the same request has the same effect as sending it once.
    fn is_idempotent(self) -> bool {
        matches!(self, Self::Get | Self::Put | Self::Delete)
    }
}

/// Whether repeating a request cannot do harm, as far as [`should_retry`] is concerned.
#[derive(Clone, Copy)]
struct RetrySafety {
    idempotent: bool,
    has_key: bool,
}

/// A failed attempt: the error to return if it is not retried, and the delay the server asked for.
struct FailedAttempt {
    error: HttpError,
    retry_after: Option<RetryAfter>,
}

impl From<HttpError> for FailedAttempt {
    fn from(error: HttpError) -> Self {
        Self {
            error,
            retry_after: None,
        }
    }
}

/// An HTTP client for one remote service, identified by its base URL.
///
/// Cloning is cheap and clones share the same connection pool, retry budget and circuit breaker.
#[derive(Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
    base_url: Arc<str>,
    auth: Auth,
    limits: Arc<Limits>,
    budget: Arc<RetryBudget>,
    breaker: CircuitBreaker,
}

/// The fixed settings every call reads, shared by clones.
struct Limits {
    retry: RetryPolicy,
    max_response_bytes: usize,
    /// The per-attempt timeout, also set on `inner`; kept to cut it to a deadline.
    timeout: Duration,
    total_timeout: Option<Duration>,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("base_url", &self.base_url)
            .field("auth", &self.auth)
            .finish_non_exhaustive()
    }
}

/// Builds an [`HttpClient`]. Defaults: no auth, a 10 second timeout per attempt, no total
/// timeout, a 1 MiB response limit, default [`PoolPolicy`], [`RetryPolicy`] and
/// [`CircuitBreakerPolicy`].
pub struct HttpClientBuilder {
    base_url: String,
    auth: Auth,
    timeout: Duration,
    pool: PoolPolicy,
    retry: RetryPolicy,
    circuit_breaker: CircuitBreakerPolicy,
    max_response_bytes: usize,
    total_timeout: Option<Duration>,
}

impl HttpClientBuilder {
    pub fn auth(mut self, auth: Auth) -> Self {
        self.auth = auth;
        self
    }

    /// The timeout of each attempt, from connecting until the response body is read.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// A deadline for the whole call, retries and the waits between them included (default:
    /// none, so only each attempt is bounded). An attempt never runs past it: its timeout is cut
    /// to the time left. A retry whose wait would pass it is not made, and the last failure is
    /// returned.
    ///
    /// With the same value as [`timeout`](Self::timeout), an attempt that times out leaves no
    /// time for a retry, so retries happen only after failures that come back quickly.
    pub fn total_timeout(mut self, total_timeout: Duration) -> Self {
        self.total_timeout = Some(total_timeout);
        self
    }

    pub fn connection_pool(mut self, pool: PoolPolicy) -> Self {
        self.pool = pool;
        self
    }

    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    pub fn circuit_breaker(mut self, circuit_breaker: CircuitBreakerPolicy) -> Self {
        self.circuit_breaker = circuit_breaker;
        self
    }

    /// The largest 2xx response body the client reads (default 1 MiB). A larger one, announced
    /// by `Content-Length` or found while reading, is [`HttpError::ResponseTooLarge`]. Error
    /// bodies are never rejected: only their first 512 bytes are read and kept.
    pub fn max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes;
        self
    }

    pub fn build(self) -> Result<HttpClient, anyhow::Error> {
        // The URL may carry credentials, so no message here prints it: only its scheme and host.
        let base_url = reqwest::Url::parse(&self.base_url)
            .map_err(|error| anyhow::anyhow!("the base URL is not a valid URL: {error}"))?;
        anyhow::ensure!(
            matches!(base_url.scheme(), "http" | "https")
                && base_url.username().is_empty()
                && base_url.password().is_none()
                && base_url.query().is_none()
                && base_url.fragment().is_none(),
            "the base URL must be http(s) with no credentials, query or fragment \
             (scheme {:?}, host {:?})",
            base_url.scheme(),
            base_url.host_str().unwrap_or_default()
        );
        let inner = self
            .pool
            .apply(reqwest::Client::builder())
            .timeout(self.timeout)
            // Never follow redirects, so auth headers and idempotency keys cannot reach another origin.
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let budget = Arc::new(RetryBudget::new(
            self.retry.budget_ratio,
            self.retry.budget_capacity,
            self.retry.budget_min_retries_per_second,
        ));
        Ok(HttpClient {
            inner,
            base_url: base_url.as_str().into(),
            auth: self.auth,
            limits: Arc::new(Limits {
                retry: self.retry,
                max_response_bytes: self.max_response_bytes,
                timeout: self.timeout,
                total_timeout: self.total_timeout,
            }),
            budget,
            breaker: CircuitBreaker::new(self.circuit_breaker),
        })
    }
}

impl HttpClient {
    pub fn builder(base_url: impl Into<String>) -> HttpClientBuilder {
        HttpClientBuilder {
            base_url: base_url.into(),
            auth: Auth::None,
            timeout: DEFAULT_TIMEOUT,
            pool: PoolPolicy::default(),
            retry: RetryPolicy::default(),
            circuit_breaker: CircuitBreakerPolicy::default(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            total_timeout: None,
        }
    }

    pub async fn get(
        &self,
        path: &str,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        self.send(Method::Get, path, None, options).await
    }

    pub async fn delete(
        &self,
        path: &str,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        self.send(Method::Delete, path, None, options).await
    }

    pub async fn post<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        self.send(Method::Post, path, Some(serialize(body)?), options)
            .await
    }

    pub async fn put<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        self.send(Method::Put, path, Some(serialize(body)?), options)
            .await
    }

    pub async fn patch<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        self.send(Method::Patch, path, Some(serialize(body)?), options)
            .await
    }

    /// Sends the request, retrying failures the [`RetryPolicy`] allows, and reads the whole
    /// response. Non-2xx answers become [`HttpError::Status`].
    ///
    /// The circuit breaker admits the call once and is told the call's final outcome once, so a
    /// call that fails every attempt is one failure. An open circuit ends the call with
    /// [`HttpError::CircuitOpen`] before anything is sent. If another call opens the breaker
    /// while this one is retrying, the retries stop and the last attempt's failure is returned.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Bytes>,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        let deadline = self
            .limits
            .total_timeout
            .map(|total| Instant::now() + total);
        let url = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        // Built once: every attempt sends a cheap clone (the body is reference-counted).
        let request = self.request(method, &url, body, &options)?;
        let retry_safe = RetrySafety {
            idempotent: method.is_idempotent(),
            has_key: options.has_idempotency_key(),
        };

        self.budget.deposit();
        // One permit per call: the breaker counts calls, not attempts.
        let Some(permit) = self.breaker.try_acquire() else {
            return Err(HttpError::CircuitOpen);
        };
        // The permit lives across the awaits, so cancelling this call drops it.
        let (result, saw_server_failure) =
            self.attempts(&request, retry_safe, deadline, &permit).await;
        match &result {
            // The call got an answer in the end, so the server is up.
            Ok(_) => permit.success(),
            // An earlier attempt may have seen the server fail even if the last error does not
            // count (a retry after a timeout can meet a 409): the call is a failure.
            Err(_) if saw_server_failure => permit.failure(),
            Err(error) => permit.resolve_error(error),
        }
        result
    }

    /// The attempts of one call, retrying failures the [`RetryPolicy`] allows, while the
    /// breaker still admits the call. Returns the last attempt's outcome, and whether any
    /// attempt failed in a way that counts against the server's health.
    ///
    /// The half-open probe makes a single attempt, so the breaker learns whether the server is
    /// back from one request instead of waiting out a whole retried call.
    async fn attempts(
        &self,
        request: &reqwest::Request,
        retry_safe: RetrySafety,
        deadline: Option<Instant>,
        permit: &Permit,
    ) -> (Result<HttpResponse, HttpError>, bool) {
        let max_attempts = if permit.is_probe() {
            1
        } else {
            self.limits.retry.max_attempts.max(1)
        };
        let mut saw_server_failure = false;
        let mut attempt = 1;
        loop {
            // The time left before the deadline, if any, bounds this attempt.
            let timeout = deadline.map(|deadline| {
                self.limits
                    .timeout
                    .min(deadline.saturating_duration_since(Instant::now()))
            });
            let failed = match self.attempt(request, timeout).await {
                Ok(response) => return (Ok(response), saw_server_failure),
                Err(failed) => failed,
            };
            saw_server_failure |= counts_as_failure(&failed.error);
            let failure = Failure::of(&failed.error).filter(|failure| {
                attempt < max_attempts
                    && should_retry(retry_safe.idempotent, retry_safe.has_key, failure)
            });
            let Some(failure) = failure else {
                return (Err(failed.error), saw_server_failure);
            };
            let delay = match failed.retry_after {
                Some(RetryAfter::Wait(delay)) => delay,
                Some(RetryAfter::TooLong) => {
                    tracing::warn!(
                        attempt,
                        "server asked to wait longer than the maximum delay"
                    );
                    return (Err(failed.error), saw_server_failure);
                }
                None => backoff(&self.limits.retry, attempt),
            };
            // The retry must have a usable share of the deadline left once the wait is over: an
            // attempt cut to a few milliseconds only times out on our side, and that would
            // replace the server's real answer with an unknown outcome.
            let min_attempt = MIN_ATTEMPT_TIME.min(self.limits.timeout);
            if deadline.is_some_and(|deadline| {
                deadline.saturating_duration_since(Instant::now() + delay) < min_attempt
            }) {
                tracing::warn!(attempt, "total timeout leaves too little time for a retry");
                return (Err(failed.error), saw_server_failure);
            }
            if !self.budget.try_withdraw() {
                tracing::warn!(attempt, "retry budget exhausted");
                return (Err(failed.error), saw_server_failure);
            }

            tracing::warn!(
                attempt,
                failure = ?failure,
                delay_ms = delay.as_millis() as u64,
                "retrying http request"
            );
            tokio::time::sleep(delay).await;
            // Another call may have opened the breaker meanwhile. An attempt was sent, so its
            // failure is returned rather than `CircuitOpen`.
            if !permit.still_admitted() {
                tracing::warn!(attempt, "circuit breaker opened; not retrying");
                return (Err(failed.error), saw_server_failure);
            }
            attempt += 1;
        }
    }

    /// The request every attempt sends: the final headers (request headers, `Content-Type`, then
    /// auth), the body and the URL, built once per call.
    fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<Bytes>,
        options: &RequestOptions,
    ) -> Result<reqwest::Request, HttpError> {
        let mut headers = self.headers(options)?;
        if body.is_some() {
            // `insert` replaces any caller-supplied value: a JSON body has exactly one content type.
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        let mut request = self
            .inner
            .request(method.as_reqwest(), url)
            .headers(headers);
        if let Some(body) = body {
            request = request.body(body);
        }
        // Bearer and basic auth are applied last, so they win over a request header of the same name.
        request = match &self.auth {
            Auth::Bearer(token) => request.bearer_auth(token.expose_secret()),
            Auth::Basic { username, password } => {
                request.basic_auth(username, Some(password.expose_secret()))
            }
            Auth::None | Auth::Header { .. } => request,
        };
        request
            .build()
            .map_err(|_| invalid_request("request could not be built"))
    }

    /// One attempt: sends a copy of the request and reads the whole response.
    /// `timeout`, when given, replaces the client's per-attempt timeout.
    async fn attempt(
        &self,
        request: &reqwest::Request,
        timeout: Option<Duration>,
    ) -> Result<HttpResponse, FailedAttempt> {
        // Only a streaming body cannot be cloned, and every body here is in memory.
        let mut request = request
            .try_clone()
            .ok_or_else(|| invalid_request("request could not be cloned"))?;
        if let Some(timeout) = timeout {
            *request.timeout_mut() = Some(timeout);
        }
        let response = self
            .inner
            .execute(request)
            .await
            .map_err(map_transport_error)?;
        let status = response.status();
        // Read before the body is consumed. Only 429 and 503 say how long to wait.
        let asked_wait = matches!(status.as_u16(), 429 | 503)
            .then(|| response.headers().get(RETRY_AFTER))
            .flatten()
            .and_then(|value| value.to_str().ok())
            .and_then(retry_after_seconds);
        let retry_after = asked_wait.map(|wanted| retry_after(wanted, &self.limits.retry));
        if status.is_success() {
            let body = read_capped(response, self.limits.max_response_bytes).await?;
            Ok(HttpResponse::new(status.as_u16(), body))
        } else {
            // The status line is the answer; the body is only diagnostic. A failure reading it
            // must not turn a definite status into an unknown outcome, which would change the
            // retry and breaker decisions.
            let body = read_prefix(response, MAX_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            Err(FailedAttempt {
                error: HttpError::Status {
                    status: status.as_u16(),
                    body: truncated_body(&body),
                    retry_after: asked_wait,
                },
                retry_after,
            })
        }
    }

    /// Request headers, then the auth header, which replaces any request header with the same name.
    fn headers(&self, options: &RequestOptions) -> Result<HeaderMap, HttpError> {
        let mut headers = HeaderMap::new();
        for (name, value) in options.headers() {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| invalid_request("invalid header name"))?;
            let value = HeaderValue::from_str(value)
                .map_err(|_| invalid_request("invalid header value"))?;
            headers.append(name, value);
        }
        match &self.auth {
            Auth::None => {}
            // The scheme is applied by `request`; drop any caller-supplied value here.
            Auth::Bearer(_) | Auth::Basic { .. } => {
                headers.remove(AUTHORIZATION);
            }
            Auth::Header { name, value } => {
                let name = HeaderName::from_bytes(name.as_bytes())
                    .map_err(|_| invalid_request("invalid auth header name"))?;
                let mut value = HeaderValue::from_str(value.expose_secret())
                    .map_err(|_| invalid_request("invalid auth header value"))?;
                value.set_sensitive(true);
                headers.insert(name, value);
            }
        }
        Ok(headers)
    }
}

/// Reads the whole body, or fails with `ResponseTooLarge` as soon as it is known to exceed `limit`.
async fn read_capped(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, HttpError> {
    let too_large = |len: u64| usize::try_from(len).map_or(true, |len| len > limit);
    if response.content_length().is_some_and(too_large) {
        return Err(HttpError::ResponseTooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_transport_error)? {
        if body.len() + chunk.len() > limit {
            return Err(HttpError::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Reads at most the first `limit` bytes of the body and drops the rest unread.
async fn read_prefix(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    while body.len() < limit
        && let Some(chunk) = response.chunk().await.map_err(map_transport_error)?
    {
        let take = chunk.len().min(limit - body.len());
        body.extend_from_slice(&chunk[..take]);
    }
    Ok(body)
}

fn serialize<B: Serialize + ?Sized>(body: &B) -> Result<Bytes, HttpError> {
    serde_json::to_vec(body)
        .map(Bytes::from)
        .map_err(|_| invalid_request("request body is not serializable as JSON"))
}

fn invalid_request(reason: &str) -> HttpError {
    HttpError::InvalidRequest {
        reason: reason.to_string(),
    }
}

/// `Connection` is reserved for failures to connect, where the request certainly never got
/// through. Any other transport error (a reset, an EOF, a body that ends early) happens after
/// the request may have been sent, so its outcome is unknown and it is reported as `Timeout`.
/// `is_connect` is checked first: a connect timeout is both, and is a connection failure.
fn map_transport_error(error: reqwest::Error) -> HttpError {
    if error.is_connect() {
        HttpError::Connection
    } else if error.is_builder() {
        invalid_request("request could not be built")
    } else {
        HttpError::Timeout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::SecretString;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use wiremock::matchers::{basic_auth, body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn a_client_with_a_non_default_pool_policy_builds_and_sends() {
        let server = MockServer::start().await;
        always(&server, 200).await;

        let http = HttpClient::builder(server.uri())
            .connection_pool(PoolPolicy {
                connect_timeout: Duration::from_secs(1),
                idle_timeout: Duration::from_secs(1),
                max_idle_per_host: 0,
                tcp_keepalive: Duration::from_secs(1),
            })
            .build();

        let http = http.expect("a non-default pool policy builds");
        let response = http.get("/things", RequestOptions::new()).await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn a_caller_supplied_content_type_does_not_duplicate_the_json_one() {
        let server = MockServer::start().await;
        always(&server, 200).await;

        let response = client(&server)
            .post(
                "/things",
                &json!({"a": 1}),
                RequestOptions::new().with_header("Content-Type", "text/plain"),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        let requests = server.received_requests().await.unwrap();
        let content_types: Vec<_> = requests[0]
            .headers
            .get_all("content-type")
            .iter()
            .map(|value| value.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(content_types, ["application/json"]);
    }

    #[tokio::test]
    async fn each_method_sends_the_right_method_path_and_json_body() {
        let server = MockServer::start().await;
        let http = client(&server);
        let body = json!({"a": 1});

        for verb in ["GET", "DELETE"] {
            Mock::given(method(verb))
                .and(path("/things"))
                .respond_with(ResponseTemplate::new(200))
                .expect(1)
                .mount(&server)
                .await;
        }
        for verb in ["POST", "PUT", "PATCH"] {
            Mock::given(method(verb))
                .and(path("/things"))
                .and(body_json(json!({"a": 1})))
                .and(header("Content-Type", "application/json"))
                .respond_with(ResponseTemplate::new(200))
                .expect(1)
                .mount(&server)
                .await;
        }

        let options = RequestOptions::new;
        assert_eq!(http.get("/things", options()).await.unwrap().status(), 200);
        assert_eq!(
            http.delete("/things", options()).await.unwrap().status(),
            200
        );
        assert_eq!(
            http.post("/things", &body, options())
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            http.put("/things", &body, options())
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            http.patch("/things", &body, options())
                .await
                .unwrap()
                .status(),
            200
        );
    }

    #[tokio::test]
    async fn bearer_basic_and_custom_header_auth_reach_the_wire() {
        let server = MockServer::start().await;
        Mock::given(path("/bearer"))
            .and(header("Authorization", "Bearer k"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/basic"))
            .and(basic_auth("u", "p"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/custom"))
            .and(header("X-Api-Key", "k"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let with_auth = |auth| {
            HttpClient::builder(server.uri())
                .auth(auth)
                .build()
                .unwrap()
        };
        let bearer = with_auth(Auth::Bearer(SecretString::from("k")));
        let basic = with_auth(Auth::Basic {
            username: "u".into(),
            password: SecretString::from("p"),
        });
        let custom = with_auth(Auth::Header {
            name: "X-Api-Key".into(),
            value: SecretString::from("k"),
        });

        bearer.get("/bearer", RequestOptions::new()).await.unwrap();
        basic.get("/basic", RequestOptions::new()).await.unwrap();
        custom.get("/custom", RequestOptions::new()).await.unwrap();
    }

    #[tokio::test]
    async fn auth_wins_over_a_request_header_with_the_same_name() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .and(header("Authorization", "Bearer k"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .auth(Auth::Bearer(SecretString::from("k")))
            .build()
            .unwrap();

        http.get(
            "/things",
            RequestOptions::new().with_header("Authorization", "evil"),
        )
        .await
        .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            requests[0].headers.get_all("Authorization").iter().count(),
            1
        );
    }

    #[tokio::test]
    async fn request_headers_are_sent() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .and(header("Idempotency-Key", "abc"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        client(&server)
            .get("/things", RequestOptions::new().with_idempotency_key("abc"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn joins_the_path_with_exactly_one_slash() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/things"))
            .respond_with(ResponseTemplate::new(200))
            .expect(4)
            .mount(&server)
            .await;

        for base in [server.uri(), format!("{}/", server.uri())] {
            let http = HttpClient::builder(base).build().unwrap();
            for request_path in ["things", "/things"] {
                http.get(request_path, RequestOptions::new()).await.unwrap();
            }
        }
    }

    #[test]
    fn build_rejects_a_base_url_without_a_scheme_or_with_a_query_or_fragment() {
        for base in [
            "api.resend.com",
            "ftp://api.resend.com",
            "https://api.resend.com/?x=1",
            "https://api.resend.com/#top",
        ] {
            assert!(HttpClient::builder(base).build().is_err(), "{base}");
        }
    }

    #[test]
    fn build_rejects_a_base_url_with_credentials_without_printing_them() {
        // Assembled from parts, so no literal `user:password@host` sits in the source.
        let (user, secret) = ("mailer", "not-a-real-credential");
        for base in [
            format!("https://{user}:{secret}@api.resend.com"),
            format!("https://{secret}@api.resend.com"),
            // Does not parse at all, so the parse error must not echo it either.
            format!("https://{user}:{secret}@"),
            // Parses with a scheme `mailer` and no host.
            format!("{user}:{secret}@api.resend.com"),
        ] {
            let error = HttpClient::builder(&base).build().unwrap_err();

            let message = format!("{error:#} {error:?}");
            assert!(!message.contains(secret), "{base}: {message}");
        }
    }

    #[tokio::test]
    async fn a_base_url_with_a_host_and_port_or_a_path_prefix_joins_correctly() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(200))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/emails"))
            .respond_with(ResponseTemplate::new(200))
            .expect(4)
            .mount(&server)
            .await;
        let address = server.address();

        let bare = HttpClient::builder(format!("http://{address}"))
            .build()
            .unwrap();
        for request_path in ["emails", "/emails"] {
            bare.get(request_path, RequestOptions::new()).await.unwrap();
        }
        for base in [
            format!("http://{address}/v1"),
            format!("http://{address}/v1/"),
        ] {
            let prefixed = HttpClient::builder(base).build().unwrap();
            for request_path in ["emails", "/emails"] {
                prefixed
                    .get(request_path, RequestOptions::new())
                    .await
                    .unwrap();
            }
        }
    }

    #[tokio::test]
    async fn non_2xx_is_a_status_error_with_a_truncated_body() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(422).set_body_string("x".repeat(2_000)))
            .mount(&server)
            .await;

        let error = client(&server)
            .get("/things", RequestOptions::new())
            .await
            .unwrap_err();

        match error {
            HttpError::Status { status, body, .. } => {
                assert_eq!(status, 422);
                assert!(body.len() <= 512);
                assert!(!body.is_empty());
            }
            other => panic!("expected a status error, got {other:?}"),
        }
    }

    fn capped_client(server_uri: String, max_response_bytes: usize) -> HttpClient {
        HttpClient::builder(server_uri)
            .timeout(Duration::from_secs(5))
            .retry(fast_retry())
            .max_response_bytes(max_response_bytes)
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn a_2xx_body_larger_than_the_limit_is_too_large_and_not_retried() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(11)))
            .mount(&server)
            .await;

        let result = capped_client(server.uri(), 10)
            .get("/things", RequestOptions::new())
            .await;

        assert!(
            matches!(result, Err(HttpError::ResponseTooLarge)),
            "got {result:?}"
        );
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn a_2xx_body_exactly_at_the_limit_is_read() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#""12345678""#))
            .mount(&server)
            .await;

        let response = capped_client(server.uri(), 10)
            .get("/things", RequestOptions::new())
            .await
            .unwrap();

        assert_eq!(response.json::<String>().unwrap(), "12345678");
    }

    #[tokio::test]
    async fn a_content_length_over_the_limit_is_rejected_before_the_body_arrives() {
        // Announces 1000 bytes but sends only 3, so reading the body would fail as `Timeout`.
        let address = one_shot_server(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc");

        let result = capped_client(format!("http://{address}"), 10)
            .get("/things", RequestOptions::new())
            .await;

        assert!(
            matches!(result, Err(HttpError::ResponseTooLarge)),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn a_chunked_2xx_body_that_grows_past_the_limit_is_too_large() {
        let address = one_shot_server(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
              8\r\n12345678\r\n8\r\n12345678\r\n0\r\n\r\n",
        );

        let result = capped_client(format!("http://{address}"), 10)
            .get("/things", RequestOptions::new())
            .await;

        assert!(
            matches!(result, Err(HttpError::ResponseTooLarge)),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn a_large_error_body_is_still_a_status_error_with_a_truncated_body() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(422).set_body_string("x".repeat(100_000)))
            .mount(&server)
            .await;

        // A limit far below the body: error bodies are cut, not rejected.
        let result = capped_client(server.uri(), 10)
            .get("/things", RequestOptions::new())
            .await;

        match result {
            Err(HttpError::Status { status, body, .. }) => {
                assert_eq!(status, 422);
                assert!(!body.is_empty());
                assert!(body.len() <= MAX_ERROR_BODY_BYTES, "{}", body.len());
            }
            other => panic!("expected a status error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn non_utf8_error_body_does_not_panic() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(400).set_body_bytes(vec![0xff, 0xfe]))
            .mount(&server)
            .await;

        let result = client(&server).get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Status { status: 400, .. })));
    }

    #[tokio::test]
    async fn a_slow_server_is_a_timeout_error() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .timeout(Duration::from_millis(100))
            .build()
            .unwrap();

        let result = http.get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Timeout)));
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_connection_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let result = http.get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Connection)));
    }

    #[tokio::test]
    async fn an_invalid_header_is_rejected_before_sending() {
        let server = MockServer::start().await;

        let result = client(&server)
            .get(
                "/things",
                RequestOptions::new().with_header("bad header\n", "v"),
            )
            .await;

        assert!(matches!(result, Err(HttpError::InvalidRequest { .. })));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unserializable_body_is_an_invalid_request() {
        let server = MockServer::start().await;
        let body: HashMap<(i32, i32), i32> = HashMap::from([((1, 2), 3)]);

        let result = client(&server)
            .post("/things", &body, RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::InvalidRequest { .. })));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_non_json_2xx_body_is_a_decode_error() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let response = client(&server)
            .get("/things", RequestOptions::new())
            .await
            .unwrap();

        assert!(matches!(response.json::<Value>(), Err(HttpError::Decode)));
    }

    /// Accepts one connection, reads some bytes, writes `reply` and closes without answering properly.
    fn one_shot_server(reply: &'static [u8]) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(reply);
        });
        address
    }

    /// Accepts one connection, writes `reply` and keeps the socket open for `hold`.
    fn held_open_server(reply: Vec<u8>, hold: Duration) -> std::net::SocketAddr {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(&reply);
            std::thread::sleep(hold);
        });
        address
    }

    #[tokio::test]
    async fn an_error_body_is_read_only_up_to_512_bytes() {
        // Announces 100 000 bytes, sends 600 and keeps the connection open: reading the whole
        // body would wait until the 2 s timeout and end in `Timeout`.
        let mut reply =
            b"HTTP/1.1 422 Unprocessable Entity\r\nContent-Length: 100000\r\n\r\n".to_vec();
        reply.extend_from_slice(&[b'x'; 600]);
        let address = held_open_server(reply, Duration::from_secs(5));
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();

        let started = std::time::Instant::now();
        let result = http.get("/things", RequestOptions::new()).await;

        match result {
            Err(HttpError::Status { status, body, .. }) => {
                assert_eq!(status, 422);
                assert!(!body.is_empty());
                assert!(body.len() <= MAX_ERROR_BODY_BYTES, "{}", body.len());
            }
            other => panic!("expected a status error, got {other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn an_error_body_that_cannot_be_read_still_gives_the_status() {
        // Announces 100 bytes, sends 3 and closes: reading the body fails after the status line.
        let address =
            one_shot_server(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 100\r\n\r\nabc");
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(2))
            .retry(RetryPolicy {
                max_attempts: 1,
                ..RetryPolicy::default()
            })
            .build()
            .unwrap();

        let result = http.get("/things", RequestOptions::new()).await;

        assert!(
            matches!(result, Err(HttpError::Status { status: 429, .. })),
            "got {result:?}"
        );
    }

    fn fast_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(20),
            ..RetryPolicy::default()
        }
    }

    fn retrying_client(server: &MockServer) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .retry(fast_retry())
            .build()
            .unwrap()
    }

    /// Answers `first` once, then 200 for every later request.
    async fn fail_once_then_succeed(server: &MockServer, first: ResponseTemplate) {
        Mock::given(path("/things"))
            .respond_with(first)
            .up_to_n_times(1)
            .mount(server)
            .await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200))
            .mount(server)
            .await;
    }

    async fn always(server: &MockServer, status: u16) {
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(status))
            .mount(server)
            .await;
    }

    async fn request_count(server: &MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    fn slow() -> ResponseTemplate {
        ResponseTemplate::new(200).set_delay(Duration::from_secs(2))
    }

    fn short_timeout_client(server: &MockServer) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_millis(100))
            .retry(fast_retry())
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn get_retries_a_500_then_succeeds() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(500)).await;

        let response = retrying_client(&server)
            .get("/things", RequestOptions::new())
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn post_without_a_key_does_not_retry_a_500() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(500)).await;

        let result = retrying_client(&server)
            .post("/things", &json!({}), RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn post_without_a_key_does_not_retry_a_timeout() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, slow()).await;

        let result = short_timeout_client(&server)
            .post("/things", &json!({}), RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Timeout)), "got {result:?}");
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn post_with_a_key_retries_a_500() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(500)).await;

        let response = retrying_client(&server)
            .post(
                "/things",
                &json!({}),
                RequestOptions::new().with_idempotency_key("k"),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn post_with_a_key_retries_a_timeout() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, slow()).await;

        let response = short_timeout_client(&server)
            .post(
                "/things",
                &json!({}),
                RequestOptions::new().with_idempotency_key("k"),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn post_retries_a_429_even_without_a_key() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(429)).await;

        let response = retrying_client(&server)
            .post("/things", &json!({}), RequestOptions::new())
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn post_without_a_key_does_not_retry_a_503() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(503)).await;

        let result = retrying_client(&server)
            .post("/things", &json!({}), RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Status { status: 503, .. })));
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn post_with_a_key_retries_a_503() {
        let server = MockServer::start().await;
        fail_once_then_succeed(&server, ResponseTemplate::new(503)).await;

        let response = retrying_client(&server)
            .post(
                "/things",
                &json!({}),
                RequestOptions::new().with_idempotency_key("k"),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
    }

    // Pins only the error kind and promptness; the retry decision for `Connection` itself is
    // pinned by the `should_retry` unit test.
    #[tokio::test]
    async fn post_retries_connection_errors_even_without_a_key() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(5))
            .retry(fast_retry())
            .build()
            .unwrap();

        let started = std::time::Instant::now();
        let result = http
            .post("/things", &json!({}), RequestOptions::new())
            .await;

        assert!(
            matches!(result, Err(HttpError::Connection)),
            "got {result:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn put_and_delete_retry_a_500_and_patch_does_not_without_a_key() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        // Three failed calls stay below the default breaker threshold of five.
        let http = retrying_client(&server);
        let body = json!({});

        let put = http.put("/things", &body, RequestOptions::new()).await;
        assert!(matches!(put, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 3);

        let delete = http.delete("/things", RequestOptions::new()).await;
        assert!(matches!(delete, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 6);

        let patch = http.patch("/things", &body, RequestOptions::new()).await;
        assert!(matches!(patch, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 7);
    }

    #[tokio::test]
    async fn a_409_is_never_retried() {
        let server = MockServer::start().await;
        always(&server, 409).await;
        let http = retrying_client(&server);

        let without_key = http.get("/things", RequestOptions::new()).await;
        assert!(matches!(
            without_key,
            Err(HttpError::Status { status: 409, .. })
        ));
        assert_eq!(request_count(&server).await, 1);

        let with_key = http
            .post(
                "/things",
                &json!({}),
                RequestOptions::new().with_idempotency_key("k"),
            )
            .await;
        assert!(matches!(
            with_key,
            Err(HttpError::Status { status: 409, .. })
        ));
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn other_4xx_is_not_retried() {
        let server = MockServer::start().await;
        always(&server, 404).await;

        let result = retrying_client(&server)
            .get("/things", RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Status { status: 404, .. })));
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn attempts_stop_at_max_attempts_and_the_last_failure_is_returned() {
        let server = MockServer::start().await;
        always(&server, 500).await;

        let result = retrying_client(&server)
            .get("/things", RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn max_attempts_of_zero_still_makes_one_attempt() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = HttpClient::builder(server.uri())
            .retry(RetryPolicy {
                max_attempts: 0,
                ..fast_retry()
            })
            .build()
            .unwrap();

        let result = http.get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 1);
    }

    /// One retry's worth of budget that is never refilled by deposits.
    fn single_retry_budget() -> RetryPolicy {
        RetryPolicy {
            budget_capacity: 1,
            budget_ratio: 0.0,
            budget_min_retries_per_second: 0.0,
            ..fast_retry()
        }
    }

    fn client_with(server: &MockServer, retry: RetryPolicy) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .retry(retry)
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn retries_stop_when_the_budget_is_spent() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = client_with(&server, single_retry_budget());

        let first = http.get("/things", RequestOptions::new()).await;
        assert!(matches!(first, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 2);

        let second = http.get("/things", RequestOptions::new()).await;
        assert!(matches!(second, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn clones_share_one_budget() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let original = client_with(&server, single_retry_budget());
        let clone = original.clone();

        let first = original.get("/things", RequestOptions::new()).await;
        assert!(matches!(first, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 2);

        let second = clone.get("/things", RequestOptions::new()).await;
        assert!(matches!(second, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn each_call_deposits_once_however_many_attempts_it_makes() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = client_with(
            &server,
            RetryPolicy {
                budget_capacity: 1,
                budget_ratio: 0.5,
                budget_min_retries_per_second: 0.0,
                ..fast_retry()
            },
        );

        // Call 1 spends the one stored retry and is refused a second.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 2);
        // Call 2 deposits 0.5, which is not enough for a retry.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 3);
        // Call 3 deposits another 0.5, which makes one retry.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 5);
    }

    #[tokio::test]
    async fn first_attempts_never_draw_on_the_budget() {
        let server = MockServer::start().await;
        always(&server, 200).await;
        let http = client_with(
            &server,
            RetryPolicy {
                budget_capacity: 0,
                budget_ratio: 0.0,
                budget_min_retries_per_second: 0.0,
                ..fast_retry()
            },
        );

        for _ in 0..3 {
            assert_eq!(
                http.get("/things", RequestOptions::new())
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn a_spent_budget_refills_over_time_so_a_quiet_client_can_retry_again() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = client_with(
            &server,
            RetryPolicy {
                budget_capacity: 1,
                budget_ratio: 0.0,
                budget_min_retries_per_second: 10.0,
                ..fast_retry()
            },
        );

        // Call 1 spends the one stored retry, and a retry takes 100 ms to come back.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 2);

        tokio::time::sleep(Duration::from_millis(300)).await;

        // Call 2 gets a retry again, although no deposit was worth a whole retry.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 4);
    }

    #[tokio::test]
    async fn a_retry_after_longer_than_the_max_delay_stops_retrying_without_spending_budget() {
        let server = MockServer::start().await;
        Mock::given(path("/limited"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "3600"))
            .mount(&server)
            .await;
        always(&server, 500).await;
        let http = client_with(
            &server,
            RetryPolicy {
                max_delay: Duration::from_secs(2),
                ..single_retry_budget()
            },
        );

        let started = std::time::Instant::now();
        let result = http.get("/limited", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Status { status: 429, .. })));
        assert_eq!(request_count(&server).await, 1);
        // Neither the hour asked for nor the 2 s maximum delay was waited.
        assert!(started.elapsed() < Duration::from_secs(1), "no sleep");
        // The one stored retry is still there for the next call.
        let _ = http.get("/things", RequestOptions::new()).await;
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn a_retry_after_within_the_max_delay_is_waited_exactly() {
        let server = MockServer::start().await;
        fail_once_then_succeed(
            &server,
            ResponseTemplate::new(503).insert_header("Retry-After", "1"),
        )
        .await;
        // The backoff is at most 1 ms, so only the header can make the client wait a second.
        let http = client_with(
            &server,
            RetryPolicy {
                base_delay: Duration::from_millis(1),
                max_delay: Duration::from_secs(2),
                ..fast_retry()
            },
        );

        let started = std::time::Instant::now();
        let response = http.get("/things", RequestOptions::new()).await.unwrap();

        let elapsed = started.elapsed();
        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 2);
        assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    fn deadline_client(server: &MockServer, total_timeout: Duration) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .total_timeout(total_timeout)
            .retry(RetryPolicy {
                max_attempts: 10,
                max_delay: Duration::from_secs(2),
                ..fast_retry()
            })
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn the_total_timeout_stops_a_retry_whose_delay_would_pass_it() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(
                ResponseTemplate::new(503)
                    .insert_header("Retry-After", "1")
                    .set_delay(Duration::from_millis(20)),
            )
            .mount(&server)
            .await;

        let started = std::time::Instant::now();
        let result = deadline_client(&server, Duration::from_millis(150))
            .get("/things", RequestOptions::new())
            .await;

        // Waiting the requested second would pass the 150 ms deadline, so it stops at once.
        assert!(matches!(result, Err(HttpError::Status { status: 503, .. })));
        assert_eq!(request_count(&server).await, 1);
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn an_attempt_never_runs_past_the_total_timeout() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(path("/things"))
            .respond_with(slow())
            .mount(&server)
            .await;

        let started = std::time::Instant::now();
        let result = deadline_client(&server, Duration::from_millis(600))
            .get("/things", RequestOptions::new())
            .await;

        // The second attempt would wait 2 s under its own 5 s timeout; the deadline cuts it.
        let elapsed = started.elapsed();
        assert!(matches!(result, Err(HttpError::Timeout)), "got {result:?}");
        assert_eq!(request_count(&server).await, 2);
        assert!(elapsed >= Duration::from_millis(550), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(1_500), "{elapsed:?}");
    }

    #[tokio::test]
    async fn a_retry_with_too_little_time_left_is_not_sent_and_the_real_answer_is_returned() {
        let server = MockServer::start().await;
        // The 429 arrives with about 20 ms of the 300 ms deadline left.
        Mock::given(path("/things"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "0")
                    .set_delay(Duration::from_millis(280)),
            )
            .mount(&server)
            .await;

        let result = deadline_client(&server, Duration::from_millis(300))
            .get("/things", RequestOptions::new())
            .await;

        // A retry would be cut to its 20 ms remainder and time out: the 429 is the answer.
        assert!(
            matches!(result, Err(HttpError::Status { status: 429, .. })),
            "got {result:?}"
        );
        assert_eq!(request_count(&server).await, 1);
    }

    #[tokio::test]
    async fn without_a_total_timeout_only_each_attempt_is_bounded() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(500).set_delay(Duration::from_millis(200)))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .timeout(Duration::from_millis(300))
            .retry(fast_retry())
            .build()
            .unwrap();

        let started = std::time::Instant::now();
        let response = http.get("/things", RequestOptions::new()).await.unwrap();

        // The call takes longer than `timeout`, so `timeout` bounds each attempt, not the call.
        assert_eq!(response.status(), 200);
        assert_eq!(request_count(&server).await, 3);
        assert!(started.elapsed() >= Duration::from_millis(400));
    }

    #[tokio::test]
    async fn a_connection_dropped_after_the_request_was_sent_is_not_a_connection_error() {
        let address = one_shot_server(b"");
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let result = http
            .post("/things", &json!({"a": 1}), RequestOptions::new())
            .await;

        assert!(matches!(result, Err(HttpError::Timeout)), "got {result:?}");
    }

    #[tokio::test]
    async fn a_body_read_failure_is_not_a_connection_error() {
        let address = one_shot_server(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc");
        let http = HttpClient::builder(format!("http://{address}"))
            .timeout(Duration::from_secs(5))
            // The one-shot server accepts a single connection, so a retry would only see a refusal.
            .retry(RetryPolicy {
                max_attempts: 1,
                ..RetryPolicy::default()
            })
            .build()
            .unwrap();

        let result = http.get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Timeout)), "got {result:?}");
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed_and_is_a_status_error() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/elsewhere"))
            .mount(&server)
            .await;
        Mock::given(path("/elsewhere"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let result = client(&server).get("/things", RequestOptions::new()).await;

        assert!(matches!(result, Err(HttpError::Status { status: 302, .. })));
        let requests = server.received_requests().await.unwrap();
        assert!(requests.iter().all(|r| r.url.path() != "/elsewhere"));
    }

    #[tokio::test]
    async fn auth_header_wins_over_a_request_header_with_the_same_name() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .and(header("X-Api-Key", "k"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .auth(Auth::Header {
                name: "X-Api-Key".into(),
                value: SecretString::from("k"),
            })
            .build()
            .unwrap();

        http.get(
            "/things",
            RequestOptions::new().with_header("X-Api-Key", "evil"),
        )
        .await
        .unwrap();

        let requests = server.received_requests().await.unwrap();
        let values: Vec<_> = requests[0].headers.get_all("X-Api-Key").iter().collect();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].to_str().unwrap(), "k");
    }

    #[tokio::test]
    async fn basic_auth_wins_over_a_request_header_with_the_same_name() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .and(basic_auth("u", "p"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .auth(Auth::Basic {
                username: "u".into(),
                password: SecretString::from("p"),
            })
            .build()
            .unwrap();

        http.get(
            "/things",
            RequestOptions::new().with_header("Authorization", "evil"),
        )
        .await
        .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(
            requests[0].headers.get_all("Authorization").iter().count(),
            1
        );
    }

    const OPEN: Duration = Duration::from_millis(30);

    /// Threshold 2, a 30 ms open duration and fast retries up to `max_attempts`.
    fn breaker_client(server: &MockServer, max_attempts: u32) -> HttpClient {
        HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .retry(RetryPolicy {
                max_attempts,
                ..fast_retry()
            })
            .circuit_breaker(CircuitBreakerPolicy {
                failure_threshold: 2,
                open_duration: OPEN,
            })
            .build()
            .unwrap()
    }

    async fn get(http: &HttpClient, path: &str) -> Result<HttpResponse, HttpError> {
        http.get(path, RequestOptions::new()).await
    }

    fn is_circuit_open(result: &Result<HttpResponse, HttpError>) -> bool {
        matches!(result, Err(HttpError::CircuitOpen))
    }

    async fn wait_out_open_duration() {
        tokio::time::sleep(OPEN + Duration::from_millis(10)).await;
    }

    #[tokio::test]
    async fn opens_after_repeated_server_failures_and_then_fails_fast() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = breaker_client(&server, 1);

        for _ in 0..2 {
            let result = get(&http, "/things").await;
            assert!(matches!(result, Err(HttpError::Status { status: 500, .. })));
        }
        let result = get(&http, "/things").await;

        assert!(is_circuit_open(&result), "got {result:?}");
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn a_429_or_404_does_not_open_it() {
        let server = MockServer::start().await;
        for (route, status) in [("/limited", 429), ("/missing", 404), ("/things", 200)] {
            Mock::given(path(route))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
        }
        let http = breaker_client(&server, 1);

        for _ in 0..5 {
            let _ = get(&http, "/limited").await;
            let _ = get(&http, "/missing").await;
        }
        let result = get(&http, "/things").await;

        assert_eq!(result.unwrap().status(), 200);
        assert_eq!(request_count(&server).await, 11);
    }

    #[tokio::test]
    async fn a_half_open_probe_that_succeeds_closes_it() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(path("/things"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let http = breaker_client(&server, 1);
        let _ = get(&http, "/things").await;
        let _ = get(&http, "/things").await;
        assert!(is_circuit_open(&get(&http, "/things").await));

        wait_out_open_duration().await;
        let probe = get(&http, "/things").await;

        assert_eq!(probe.unwrap().status(), 200);
        // Closed, not half-open: requests after the probe flow again.
        assert_eq!(get(&http, "/things").await.unwrap().status(), 200);
        assert_eq!(get(&http, "/things").await.unwrap().status(), 200);
        assert_eq!(request_count(&server).await, 5);
    }

    #[tokio::test]
    async fn a_half_open_probe_that_fails_reopens_it() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = breaker_client(&server, 1);
        let _ = get(&http, "/things").await;
        let _ = get(&http, "/things").await;

        wait_out_open_duration().await;
        let probe = get(&http, "/things").await;
        let after = get(&http, "/things").await;

        assert!(matches!(probe, Err(HttpError::Status { status: 500, .. })));
        assert!(is_circuit_open(&after), "got {after:?}");
        assert_eq!(request_count(&server).await, 3);
    }

    #[tokio::test]
    async fn a_call_that_fails_every_attempt_counts_as_one_failure() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = breaker_client(&server, 3);

        // Threshold 2: the first call's three failed attempts are one failed call.
        let first = get(&http, "/things").await;
        assert!(matches!(first, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 3);
        let second = get(&http, "/things").await;
        assert!(matches!(second, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 6);

        let third = get(&http, "/things").await;
        assert!(is_circuit_open(&third), "got {third:?}");
        assert_eq!(request_count(&server).await, 6);
    }

    #[tokio::test]
    async fn a_retrying_call_stops_when_another_call_opens_the_breaker() {
        let server = MockServer::start().await;
        // The slow call's first attempt fails long after the fast call has failed.
        Mock::given(path("/slow-fail"))
            .respond_with(ResponseTemplate::new(500).set_delay(Duration::from_millis(200)))
            .mount(&server)
            .await;
        Mock::given(path("/fail"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .timeout(Duration::from_secs(5))
            .retry(fast_retry())
            .circuit_breaker(CircuitBreakerPolicy {
                failure_threshold: 1,
                open_duration: Duration::from_secs(30),
            })
            .build()
            .unwrap();
        let (retrying, opening) = (http.clone(), http.clone());

        // Both calls are admitted on their first poll, before either attempt returns.
        let (slow, fast) = tokio::join!(get(&retrying, "/slow-fail"), get(&opening, "/fail"));

        assert!(matches!(fast, Err(HttpError::Status { status: 500, .. })));
        // The retry is not sent, and the attempt that was sent is reported, not `CircuitOpen`.
        assert!(
            matches!(slow, Err(HttpError::Status { status: 500, .. })),
            "got {slow:?}"
        );
        let requests = server.received_requests().await.unwrap();
        let slow_requests = requests
            .iter()
            .filter(|r| r.url.path() == "/slow-fail")
            .count();
        assert_eq!(slow_requests, 1);
        assert!(is_circuit_open(&get(&http, "/fail").await));
    }

    #[tokio::test]
    async fn the_half_open_probe_makes_a_single_attempt() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let http = breaker_client(&server, 3);
        let _ = get(&http, "/things").await;
        let _ = get(&http, "/things").await;
        assert_eq!(request_count(&server).await, 6);
        wait_out_open_duration().await;

        // The probe is not retried: the breaker learns the answer from one request.
        let probe = get(&http, "/things").await;

        assert!(matches!(probe, Err(HttpError::Status { status: 500, .. })));
        assert_eq!(request_count(&server).await, 7);
        assert!(is_circuit_open(&get(&http, "/things").await));
    }

    /// Odd requests are slow, even ones answer 409: a keyed retry after a timeout finds the
    /// original request still in flight.
    struct SlowThenConflict(std::sync::atomic::AtomicUsize);

    impl wiremock::Respond for SlowThenConflict {
        fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
            if (self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst)).is_multiple_of(2) {
                slow()
            } else {
                ResponseTemplate::new(409)
            }
        }
    }

    #[tokio::test]
    async fn a_call_that_timed_out_before_a_409_still_counts_as_a_failure() {
        let server = MockServer::start().await;
        Mock::given(path("/things"))
            .respond_with(SlowThenConflict(Default::default()))
            .mount(&server)
            .await;
        let http = HttpClient::builder(server.uri())
            .timeout(Duration::from_millis(100))
            .retry(fast_retry())
            .circuit_breaker(CircuitBreakerPolicy {
                failure_threshold: 2,
                open_duration: Duration::from_secs(30),
            })
            .build()
            .unwrap();
        let keyed = || RequestOptions::new().with_idempotency_key("key-1");

        // Each call ends on the 409, but its first attempt timed out.
        for _ in 0..2 {
            let result = http.post("/things", &json!({}), keyed()).await;
            assert!(
                matches!(result, Err(HttpError::Status { status: 409, .. })),
                "got {result:?}"
            );
        }
        let result = http.post("/things", &json!({}), keyed()).await;

        assert!(is_circuit_open(&result), "got {result:?}");
        assert_eq!(request_count(&server).await, 4);
    }

    #[tokio::test]
    async fn clones_share_one_breaker() {
        let server = MockServer::start().await;
        always(&server, 500).await;
        let original = breaker_client(&server, 1);
        let clone = original.clone();

        let _ = get(&original, "/things").await;
        let _ = get(&clone, "/things").await;

        assert!(is_circuit_open(&get(&original, "/things").await));
        assert!(is_circuit_open(&get(&clone, "/things").await));
        assert_eq!(request_count(&server).await, 2);
    }

    #[tokio::test]
    async fn a_cancelled_probe_lets_the_next_request_probe_immediately() {
        let server = MockServer::start().await;
        for (route, response) in [
            ("/fail", ResponseTemplate::new(500)),
            ("/slow", slow()),
            ("/things", ResponseTemplate::new(200)),
        ] {
            Mock::given(path(route))
                .respond_with(response)
                .mount(&server)
                .await;
        }
        let http = breaker_client(&server, 1);
        let _ = get(&http, "/fail").await;
        let _ = get(&http, "/fail").await;
        wait_out_open_duration().await;

        // Dropping the request future while the probe is in flight drops its permit.
        let cancelled = tokio::time::timeout(Duration::from_millis(100), get(&http, "/slow")).await;
        assert!(cancelled.is_err(), "the probe should still be in flight");

        // No new open duration: the very next request is the probe, and it closes the breaker.
        assert_eq!(get(&http, "/things").await.unwrap().status(), 200);
        assert_eq!(get(&http, "/things").await.unwrap().status(), 200);
        assert_eq!(request_count(&server).await, 5);
    }

    #[test]
    fn debug_does_not_show_the_api_key() {
        let http = HttpClient::builder("https://api.example.com")
            .auth(Auth::Header {
                name: "X-Api-Key".into(),
                value: SecretString::from("s3cret"),
            })
            .build()
            .unwrap();

        let debug = format!("{http:?}");

        assert!(!debug.contains("s3cret"));
        assert!(debug.contains("https://api.example.com"));
    }

    #[test]
    fn debug_hides_the_secrets_of_every_auth_scheme() {
        let schemes = [
            (
                Auth::Bearer(SecretString::from("s3cret-bearer")),
                "s3cret-bearer",
            ),
            (
                Auth::Basic {
                    username: "mailer".into(),
                    password: SecretString::from("s3cret-basic"),
                },
                "s3cret-basic",
            ),
            (
                Auth::Header {
                    name: "X-Api-Key".into(),
                    value: SecretString::from("s3cret-header"),
                },
                "s3cret-header",
            ),
        ];

        for (auth, secret) in schemes {
            let http = HttpClient::builder("https://api.example.com")
                .auth(auth)
                .build()
                .unwrap();

            let debug = format!("{http:?}");

            assert!(!debug.contains(secret), "{secret} leaked in {debug}");
            assert!(debug.contains("https://api.example.com"), "{debug}");
        }
    }
}
