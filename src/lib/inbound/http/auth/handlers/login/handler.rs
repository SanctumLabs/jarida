use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::login_request::LoginError;
use crate::inbound::http::auth::handlers::dto::token_response_dto::TokenResponseDto;
use crate::inbound::http::auth::handlers::login::login_request_dto::{
    LoginRequestDto, ParseLoginHttpRequestError,
};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Every way a login body can be wrong is the same failed login as a wrong password, so the
/// response does not tell a client which emails are valid.
impl From<ParseLoginHttpRequestError> for ApiError {
    fn from(_: ParseLoginHttpRequestError) -> Self {
        Self::Unauthorized(LoginError::InvalidCredentials.to_string())
    }
}

impl From<LoginError> for ApiError {
    fn from(e: LoginError) -> Self {
        match e {
            LoginError::InvalidCredentials => Self::Unauthorized(e.to_string()),
            LoginError::TooManyAttempts { retry_at } => {
                Self::too_many_requests(e.to_string(), retry_at)
            }
            LoginError::Unknown(cause) => cause.into(),
        }
    }
}

#[tracing::instrument(name = "Login request", skip_all)]
pub async fn login<A: AuthenticationServicePort>(
    request: web::Json<LoginRequestDto>,
    access_service: web::Data<A>,
) -> Result<ApiSuccess<TokenResponseDto>, ApiError> {
    let domain_req = request.try_into_domain()?;
    let tokens = access_service.login(&domain_req).await?;

    Ok(ApiSuccess::new(StatusCode::OK, TokenResponseDto::from(&tokens)).no_store())
}

#[cfg(test)]
mod tests {
    use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
    use crate::domain::access::ports::dto::accept_invite_request::{
        AcceptInviteError, AcceptInviteRequest,
    };
    use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
    use crate::domain::access::ports::dto::login_request::{
        AuthenticateError, IssuedTokens, LoginError, LoginRequest, LogoutError, RefreshError,
    };
    use crate::domain::access::values::{AccessToken, IssuedAccessToken, RefreshToken};
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        UnusedNewsletterService, UnusedPublisherService, UnusedSubscriptionService,
        unused_admin_service,
    };
    use actix_web::{App, test, web};
    use anyhow::anyhow;
    use chrono::{TimeDelta, Utc};

    /// Stub adapter for [AuthenticationServicePort] that answers every login the same way.
    #[derive(Debug, Clone)]
    enum StubService {
        Issues,
        InvalidCredentials,
        TooManyAttempts,
        Fails,
    }

    fn tokens() -> IssuedTokens {
        IssuedTokens {
            access: IssuedAccessToken {
                token: AccessToken::new("header.payload.signature".to_string()),
                expires_in_seconds: 900,
            },
            refresh: RefreshToken::new(&"ab".repeat(32)).unwrap(),
        }
    }

    impl AuthenticationServicePort for StubService {
        async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
            match self {
                StubService::Issues => Ok(tokens()),
                StubService::InvalidCredentials => Err(LoginError::InvalidCredentials),
                StubService::TooManyAttempts => Err(LoginError::TooManyAttempts {
                    retry_at: Utc::now() + TimeDelta::seconds(120),
                }),
                StubService::Fails => Err(anyhow!("connection refused").into()),
            }
        }

        async fn refresh(&self, _: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
            unimplemented!("the login handler never refreshes")
        }

        async fn logout(&self, _: &RefreshToken) -> Result<(), LogoutError> {
            unimplemented!("the login handler never logs out")
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
            unimplemented!("the login handler never authenticates")
        }

        async fn accept_invite(&self, _: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
            unimplemented!("the login handler never accepts an invite")
        }
    }

    unused_admin_service!(StubService);

    async fn post_login(
        service: StubService,
        body: &'static str,
    ) -> actix_web::dev::ServiceResponse {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(UnusedSubscriptionService),
            web::Data::new(service),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let request = test::TestRequest::post()
            .uri("/api/v1/auth/login")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request();
        test::call_service(&app, request).await
    }

    async fn status_and_body(service: StubService, body: &'static str) -> (u16, String) {
        let response = post_login(service, body).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    const VALID_BODY: &str =
        r#"{"email": "ursula@example.com", "password": "a long enough password"}"#;
    const GENERIC: &str = "invalid email or password";

    #[actix_web::test]
    async fn valid_credentials_return_tokens() {
        let (status, body) = status_and_body(StubService::Issues, VALID_BODY).await;

        assert_eq!(status, 200);
        assert!(body.contains(r#""token_type":"Bearer""#), "{body}");
        assert!(body.contains(r#""expires_in":900"#), "{body}");
        assert!(
            body.contains(r#""access_token":"header.payload.signature""#),
            "{body}"
        );
        assert!(
            body.contains(&format!(r#""refresh_token":"{}""#, "ab".repeat(32))),
            "{body}"
        );
    }

    #[actix_web::test]
    async fn tokens_are_not_cached() {
        let response = post_login(StubService::Issues, VALID_BODY).await;

        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers().get("Cache-Control").unwrap(), "no-store");
        assert_eq!(response.headers().get("Pragma").unwrap(), "no-cache");
    }

    #[actix_web::test]
    async fn invalid_credentials_are_401_with_the_generic_message() {
        let response = post_login(StubService::InvalidCredentials, VALID_BODY).await;

        assert_eq!(response.status().as_u16(), 401);
        assert_eq!(
            response.headers().get("WWW-Authenticate").unwrap(),
            "Bearer"
        );
        let body = String::from_utf8(test::read_body(response).await.to_vec()).unwrap();
        assert!(body.contains(GENERIC), "{body}");
    }

    #[actix_web::test]
    async fn a_malformed_email_is_the_same_401() {
        let (status, body) = status_and_body(
            StubService::Issues,
            r#"{"email": "not-an-email", "password": "a long enough password"}"#,
        )
        .await;

        assert_eq!(status, 401);
        assert!(body.contains(GENERIC), "{body}");
    }

    #[actix_web::test]
    async fn a_short_password_is_the_same_401() {
        let (status, body) = status_and_body(
            StubService::Issues,
            r#"{"email": "ursula@example.com", "password": "short"}"#,
        )
        .await;

        assert_eq!(status, 401);
        assert!(body.contains(GENERIC), "{body}");
    }

    #[actix_web::test]
    async fn a_too_long_password_is_the_same_401() {
        let body = format!(
            r#"{{"email": "ursula@example.com", "password": "{}"}}"#,
            "x".repeat(129)
        );
        let (status, response) =
            status_and_body(StubService::Issues, Box::leak(body.into_boxed_str())).await;

        assert_eq!(status, 401);
        assert!(response.contains(GENERIC), "{response}");
    }

    #[actix_web::test]
    async fn too_many_attempts_is_429_with_retry_after() {
        let response = post_login(StubService::TooManyAttempts, VALID_BODY).await;

        assert_eq!(response.status().as_u16(), 429);
        let retry_after: u64 = response
            .headers()
            .get("Retry-After")
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((119..=120).contains(&retry_after), "{retry_after}");
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let (status, body) = status_and_body(StubService::Fails, VALID_BODY).await;

        assert_eq!(status, 500);
        assert!(!body.contains("connection refused"), "{body}");
    }

    #[actix_web::test]
    async fn missing_fields_are_400() {
        let (status, _) = status_and_body(StubService::Issues, r#"{"email": "a@b.co"}"#).await;
        assert_eq!(status, 400);
    }
}
