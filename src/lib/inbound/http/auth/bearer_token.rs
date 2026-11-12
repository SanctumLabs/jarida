use crate::domain::access::ports::dto::login_request::AuthenticateError;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::dev::Payload;
use actix_web::http::header::AUTHORIZATION;
use actix_web::{FromRequest, HttpRequest};
use std::fmt::{Debug, Formatter};
use std::future::{Ready, ready};

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the admin handlers extract it in Task 12")
)]
const MALFORMED: &str = "missing or malformed bearer token";

/// The access token from an `Authorization: Bearer <token>` header.
///
/// The scheme is matched without regard to letter case and whitespace around the token is
/// ignored. A handler passes [`BearerToken::as_str`] to `authenticate`; the token itself is
/// checked there, not here.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the admin handlers extract it in Task 12")
)]
#[derive(Clone, PartialEq, Eq)]
pub struct BearerToken(String);

/// Redacted: an access token in a log line is a login for whoever reads it.
impl Debug for BearerToken {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("BearerToken(<redacted>)")
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the admin handlers extract it in Task 12")
)]
impl BearerToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn parse(header: &str) -> Option<Self> {
        let (scheme, token) = header.trim().split_once(char::is_whitespace)?;
        let token = token.trim();
        (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty())
            .then(|| Self(token.to_string()))
    }
}

impl FromRequest for BearerToken {
    type Error = ApiError;
    type Future = Ready<Result<Self, ApiError>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let token = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(Self::parse)
            .ok_or_else(|| ApiError::Unauthorized(MALFORMED.to_string()));
        ready(token)
    }
}

impl From<AuthenticateError> for ApiError {
    fn from(e: AuthenticateError) -> Self {
        match e {
            AuthenticateError::Unauthenticated => Self::Unauthorized(e.to_string()),
            AuthenticateError::Unknown(cause) => cause.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BearerToken;
    use crate::inbound::http::responses::api_error::ApiError;
    use actix_web::{App, test, web};

    async fn echo(token: BearerToken) -> Result<String, ApiError> {
        Ok(token.as_str().to_string())
    }

    /// GETs a route that echoes the bearer token, with `authorization` as the header if any.
    async fn get_with(authorization: Option<&str>) -> (u16, String) {
        let app = test::init_service(App::new().route("/echo", web::get().to(echo))).await;
        let mut request = test::TestRequest::get().uri("/echo");
        if let Some(value) = authorization {
            request = request.insert_header(("Authorization", value));
        }
        let response = test::call_service(&app, request.to_request()).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[actix_web::test]
    async fn no_header_is_401() {
        let (status, body) = get_with(None).await;
        assert_eq!(status, 401);
        assert!(body.contains("missing or malformed bearer token"), "{body}");
    }

    #[actix_web::test]
    async fn basic_scheme_is_401() {
        let (status, _) = get_with(Some("Basic dXNlcjpwYXNz")).await;
        assert_eq!(status, 401);
    }

    #[actix_web::test]
    async fn bearer_without_token_is_401() {
        for value in ["Bearer", "Bearer ", "Bearer    "] {
            let (status, _) = get_with(Some(value)).await;
            assert_eq!(status, 401, "{value:?}");
        }
    }

    #[actix_web::test]
    async fn a_token_without_a_scheme_is_401() {
        let (status, _) = get_with(Some("abc123")).await;
        assert_eq!(status, 401);
    }

    #[actix_web::test]
    async fn the_token_is_extracted() {
        let (status, body) = get_with(Some("Bearer abc.def.ghi")).await;
        assert_eq!((status, body.as_str()), (200, "abc.def.ghi"));
    }

    #[actix_web::test]
    async fn lowercase_bearer_is_accepted() {
        let (status, body) = get_with(Some("bearer abc")).await;
        assert_eq!((status, body.as_str()), (200, "abc"));
    }

    #[actix_web::test]
    async fn extra_spaces_are_trimmed() {
        let (status, body) = get_with(Some("BEARER    abc  ")).await;
        assert_eq!((status, body.as_str()), (200, "abc"));
    }

    #[actix_web::test]
    async fn debug_does_not_reveal_the_token() {
        let token = BearerToken::parse("Bearer secret-token").unwrap();
        assert!(!format!("{token:?}").contains("secret-token"));
    }
}
