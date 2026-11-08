//! Generic HTTP client: JSON bodies, auth, per-request headers, a request timeout
//! and connection pool settings.
use super::auth::Auth;
use super::error::{HttpError, truncated_body};
use super::pool::PoolPolicy;
use super::request::RequestOptions;
use super::response::HttpResponse;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use secrecy::ExposeSecret;
use serde::Serialize;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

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
}

/// An HTTP client for one remote service, identified by its base URL.
///
/// Cloning is cheap and clones share the same connection pool.
#[derive(Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
    base_url: Arc<str>,
    auth: Auth,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient")
            .field("base_url", &self.base_url)
            .field("auth", &self.auth)
            .finish_non_exhaustive()
    }
}

/// Builds an [`HttpClient`]. Defaults: no auth, a 10 second timeout, default [`PoolPolicy`].
pub struct HttpClientBuilder {
    base_url: String,
    auth: Auth,
    timeout: Duration,
    pool: PoolPolicy,
}

impl HttpClientBuilder {
    pub fn auth(mut self, auth: Auth) -> Self {
        self.auth = auth;
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn connection_pool(mut self, pool: PoolPolicy) -> Self {
        self.pool = pool;
        self
    }

    pub fn build(self) -> Result<HttpClient, anyhow::Error> {
        let inner = self
            .pool
            .apply(reqwest::Client::builder())
            .timeout(self.timeout)
            // Never follow redirects, so auth headers and idempotency keys cannot reach another origin.
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(HttpClient {
            inner,
            base_url: self.base_url.into(),
            auth: self.auth,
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

    /// Sends one request and reads the whole response. Non-2xx answers become
    /// [`HttpError::Status`].
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        options: RequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        let url = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let mut request = self
            .inner
            .request(method.as_reqwest(), url)
            .headers(self.headers(&options)?);
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        // Bearer and basic auth are applied last, so they win over a request header of the same name.
        request = match &self.auth {
            Auth::Bearer(token) => request.bearer_auth(token.expose_secret()),
            Auth::Basic { username, password } => {
                request.basic_auth(username, Some(password.expose_secret()))
            }
            Auth::None | Auth::Header { .. } => request,
        };

        let response = request.send().await.map_err(map_transport_error)?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(map_transport_error)?;
        if status.is_success() {
            Ok(HttpResponse::new(status.as_u16(), bytes.to_vec()))
        } else {
            Err(HttpError::Status {
                status: status.as_u16(),
                body: truncated_body(&bytes),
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
            // The scheme is applied by `send`; drop any caller-supplied value here.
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

fn serialize<B: Serialize + ?Sized>(body: &B) -> Result<Vec<u8>, HttpError> {
    serde_json::to_vec(body)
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
            HttpError::Status { status, body } => {
                assert_eq!(status, 422);
                assert!(body.len() <= 512);
                assert!(!body.is_empty());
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
}
