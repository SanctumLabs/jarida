use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::accept_invite_request::AcceptInviteError;
use crate::inbound::http::auth::handlers::accept_invite::accept_invite_request_dto::{
    AcceptInviteRequestDto, ParseAcceptInviteHttpRequestError,
};
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{HttpResponse, web};

const INVALID_INVITE: &str = "invalid or expired invite";

impl From<ParseAcceptInviteHttpRequestError> for ApiError {
    fn from(e: ParseAcceptInviteHttpRequestError) -> Self {
        match e {
            ParseAcceptInviteHttpRequestError::Token(_) => {
                Self::BadRequest(INVALID_INVITE.to_string())
            }
            ParseAcceptInviteHttpRequestError::Password(_) => Self::BadRequest(e.to_string()),
        }
    }
}

impl From<AcceptInviteError> for ApiError {
    fn from(e: AcceptInviteError) -> Self {
        match e {
            AcceptInviteError::InvalidInvite => Self::BadRequest(INVALID_INVITE.to_string()),
            AcceptInviteError::Unknown(cause) => cause.into(),
        }
    }
}

#[tracing::instrument(name = "Accept invite request", skip_all)]
pub async fn accept_invite<A: AuthenticationServicePort>(
    request: web::Json<AcceptInviteRequestDto>,
    access_service: web::Data<A>,
) -> Result<HttpResponse, ApiError> {
    let domain_req = request.try_into_domain()?;
    access_service.accept_invite(&domain_req).await?;

    Ok(HttpResponse::NoContent().finish())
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
    use crate::domain::access::values::RefreshToken;
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        UnusedNewsletterService, UnusedPublisherService, UnusedSubscriptionService,
        unused_admin_service,
    };
    use actix_web::{App, test, web};

    /// Stub adapter for [AuthenticationServicePort]: one Invite token is usable.
    #[derive(Debug, Clone)]
    struct StubService;

    fn good_token() -> String {
        "ab".repeat(32)
    }

    impl AuthenticationServicePort for StubService {
        async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
            unimplemented!("the accept handler never logs in")
        }

        async fn refresh(&self, _: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
            unimplemented!("the accept handler never refreshes")
        }

        async fn logout(&self, _: &RefreshToken) -> Result<(), LogoutError> {
            unimplemented!("the accept handler never logs out")
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
            unimplemented!("the accept handler never authenticates")
        }

        async fn accept_invite(&self, req: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
            if req.token().as_ref() == good_token() {
                Ok(())
            } else {
                Err(AcceptInviteError::InvalidInvite)
            }
        }
    }

    unused_admin_service!(StubService);

    async fn post_accept(token: &str, password: &str) -> (u16, String) {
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
            .uri("/api/v1/auth/invites/accept")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(format!(
                r#"{{"token": "{token}", "password": "{password}"}}"#
            ))
            .to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[actix_web::test]
    async fn accepting_is_204() {
        let (status, body) = post_accept(&good_token(), "a long enough password").await;

        assert_eq!(status, 204);
        assert!(body.is_empty());
    }

    #[actix_web::test]
    async fn an_invalid_invite_is_400() {
        let (status, body) = post_accept(&"00".repeat(32), "a long enough password").await;

        assert_eq!(status, 400);
        assert!(body.contains("invalid or expired invite"), "{body}");
    }

    #[actix_web::test]
    async fn a_malformed_invite_token_is_the_same_400() {
        let (status, body) = post_accept("not-a-token", "a long enough password").await;

        assert_eq!(status, 400);
        assert!(body.contains("invalid or expired invite"), "{body}");
    }

    #[actix_web::test]
    async fn a_weak_password_is_400_with_the_reason() {
        let (status, body) = post_accept(&good_token(), "short").await;

        assert_eq!(status, 400);
        assert!(
            body.contains("password must be at least 12 characters"),
            "{body}"
        );
    }

    #[actix_web::test]
    async fn a_too_long_password_is_400_with_the_reason() {
        let (status, body) = post_accept(&good_token(), &"x".repeat(129)).await;

        assert_eq!(status, 400);
        assert!(
            body.contains("password must be at most 128 characters"),
            "{body}"
        );
    }
}
