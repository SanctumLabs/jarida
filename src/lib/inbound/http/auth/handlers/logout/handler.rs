use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::login_request::LogoutError;
use crate::inbound::http::auth::handlers::refresh::handler::refresh_token_from;
use crate::inbound::http::auth::handlers::refresh::refresh_request_dto::RefreshRequestDto;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{HttpResponse, web};

impl From<LogoutError> for ApiError {
    fn from(e: LogoutError) -> Self {
        match e {
            LogoutError::Unknown(cause) => cause.into(),
        }
    }
}

/// Ends the Session of a refresh token. The answer is `204` whether or not the token named a
/// live Session, malformed or not, so a client learns nothing from logging out twice.
#[tracing::instrument(name = "Logout request", skip_all)]
pub async fn logout<A: AuthenticationServicePort>(
    request: web::Json<RefreshRequestDto>,
    access_service: web::Data<A>,
) -> Result<HttpResponse, ApiError> {
    if let Ok(token) = refresh_token_from(&request) {
        access_service.logout(&token).await?;
    }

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
    use std::sync::{Arc, Mutex};

    /// Stub adapter for [AuthenticationServicePort] that records the tokens it is asked to end.
    #[derive(Debug, Clone, Default)]
    struct StubService {
        logged_out: Arc<Mutex<Vec<RefreshToken>>>,
    }

    impl AuthenticationServicePort for StubService {
        async fn login(&self, _: &LoginRequest) -> Result<IssuedTokens, LoginError> {
            unimplemented!("the logout handler never logs in")
        }

        async fn refresh(&self, _: &RefreshToken) -> Result<IssuedTokens, RefreshError> {
            unimplemented!("the logout handler never refreshes")
        }

        async fn logout(&self, token: &RefreshToken) -> Result<(), LogoutError> {
            self.logged_out.lock().unwrap().push(token.clone());
            Ok(())
        }

        async fn authenticate(&self, _: &str) -> Result<AuthenticatedAccount, AuthenticateError> {
            unimplemented!("the logout handler never authenticates")
        }

        async fn accept_invite(&self, _: &AcceptInviteRequest) -> Result<(), AcceptInviteError> {
            unimplemented!("the logout handler never accepts an invite")
        }
    }

    unused_admin_service!(StubService);

    async fn post_logout(service: &StubService, body: String) -> (u16, Vec<u8>) {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(UnusedSubscriptionService),
            web::Data::new(service.clone()),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let request = test::TestRequest::post()
            .uri("/api/v1/auth/logout")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status().as_u16();
        (status, test::read_body(response).await.to_vec())
    }

    #[actix_web::test]
    async fn logout_is_204() {
        let service = StubService::default();
        let token = "cd".repeat(32);

        let (status, body) =
            post_logout(&service, format!(r#"{{"refresh_token": "{token}"}}"#)).await;

        assert_eq!(status, 204);
        assert!(body.is_empty());
        let ended = service.logged_out.lock().unwrap();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].as_ref(), token);
    }

    #[actix_web::test]
    async fn a_malformed_token_is_204_and_ends_nothing() {
        let service = StubService::default();

        let (status, body) =
            post_logout(&service, r#"{"refresh_token": "nope"}"#.to_string()).await;

        assert_eq!(status, 204);
        assert!(body.is_empty());
        assert!(service.logged_out.lock().unwrap().is_empty());
    }

    #[actix_web::test]
    async fn a_missing_token_is_400() {
        let (status, _) = post_logout(&StubService::default(), "{}".to_string()).await;
        assert_eq!(status, 400);
    }
}
