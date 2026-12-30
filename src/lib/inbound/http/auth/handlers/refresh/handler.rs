use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::login_request::RefreshError;
use crate::domain::access::values::RefreshToken;
use crate::inbound::http::auth::handlers::dto::token_response_dto::TokenResponseDto;
use crate::inbound::http::auth::handlers::refresh::refresh_request_dto::RefreshRequestDto;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<RefreshError> for ApiError {
    fn from(e: RefreshError) -> Self {
        match e {
            RefreshError::InvalidRefreshToken => Self::Unauthorized(e.to_string()),
            RefreshError::Unknown(cause) => cause.into(),
        }
    }
}

/// Reads the refresh token from the request body. The one place that knows where it comes from:
/// a browser client would send it in a cookie instead, and only this function would change.
/// Logout reads it here too.
///
/// A malformed token cannot be a live Session, so it is the same `401` as an unknown one.
pub(crate) fn refresh_token_from(body: &RefreshRequestDto) -> Result<RefreshToken, ApiError> {
    RefreshToken::new(&body.refresh_token)
        .map_err(|_| ApiError::Unauthorized(RefreshError::InvalidRefreshToken.to_string()))
}

#[tracing::instrument(name = "Refresh request", skip_all)]
pub async fn refresh<A: AuthenticationServicePort>(
    request: web::Json<RefreshRequestDto>,
    access_service: web::Data<A>,
) -> Result<ApiSuccess<TokenResponseDto>, ApiError> {
    let token = refresh_token_from(&request)?;
    let tokens = access_service.refresh(&token).await?;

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

    /// Stub adapter for [AuthenticationServicePort]: it accepts one refresh token and rotates it
    /// to another.
    #[derive(Debug, Clone)]
    struct StubService;

    fn current_token() -> RefreshToken {
        RefreshToken::new(&"cd".repeat(32)).unwrap()
    }

    impl AuthenticationServicePort for StubService {
        async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
            unimplemented!("the refresh handler never logs in")
        }

        async fn refresh(&self, token: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
            if *token != current_token() {
                return Err(RefreshError::InvalidRefreshToken);
            }
            Ok(IssuedTokens {
                access: IssuedAccessToken {
                    token: AccessToken::new("new.access.token".to_string()),
                    expires_in_seconds: 900,
                },
                refresh: RefreshToken::new(&"ef".repeat(32)).unwrap(),
            })
        }

        async fn logout(&self, _: &RefreshToken) -> Result<(), LogoutError> {
            unimplemented!("the refresh handler never logs out")
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
            unimplemented!("the refresh handler never authenticates")
        }

        async fn accept_invite(&self, _: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
            unimplemented!("the refresh handler never accepts an invite")
        }
    }

    unused_admin_service!(StubService);

    async fn refresh_response(body: String) -> actix_web::dev::ServiceResponse {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(UnusedSubscriptionService),
            web::Data::new(StubService),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let request = test::TestRequest::post()
            .uri("/api/v1/auth/refresh")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request();
        test::call_service(&app, request).await
    }

    async fn post_refresh(body: String) -> (u16, String) {
        let response = refresh_response(body).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    fn body_with(token: &str) -> String {
        format!(r#"{{"refresh_token": "{token}"}}"#)
    }

    #[actix_web::test]
    async fn a_valid_token_returns_new_tokens() {
        let (status, body) = post_refresh(body_with(current_token().as_ref())).await;

        assert_eq!(status, 200);
        assert!(body.contains(r#""token_type":"Bearer""#), "{body}");
        assert!(
            body.contains(r#""access_token":"new.access.token""#),
            "{body}"
        );
        assert!(
            body.contains(&format!(r#""refresh_token":"{}""#, "ef".repeat(32))),
            "{body}"
        );
    }

    #[actix_web::test]
    async fn new_tokens_are_not_cached() {
        let response = refresh_response(body_with(current_token().as_ref())).await;

        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers().get("Cache-Control").unwrap(), "no-store");
        assert_eq!(response.headers().get("Pragma").unwrap(), "no-cache");
    }

    #[actix_web::test]
    async fn an_invalid_token_is_401() {
        let (status, body) = post_refresh(body_with(&"00".repeat(32))).await;

        assert_eq!(status, 401);
        assert!(body.contains("invalid refresh token"), "{body}");
    }

    #[actix_web::test]
    async fn a_malformed_token_is_401() {
        for token in ["", "not-hex", &"AB".repeat(32)] {
            let (status, body) = post_refresh(body_with(token)).await;
            assert_eq!(status, 401, "{token:?}");
            assert!(body.contains("invalid refresh token"), "{body}");
        }
    }

    #[actix_web::test]
    async fn a_missing_token_is_400() {
        let (status, _) = post_refresh("{}".to_string()).await;
        assert_eq!(status, 400);
    }
}
