use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::handlers::dto::account_response_dto::AccountResponseDto;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// The Account behind the bearer token.
pub async fn me<A: AuthenticationServicePort + AdminServicePort>(
    token: BearerToken,
    access_service: web::Data<A>,
) -> Result<ApiSuccess<AccountResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        AccountResponseDto::from(&caller.account),
    ))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    #[actix_web::test]
    async fn me_returns_the_caller() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let request = TestRequest::get()
            .uri("/api/v1/admin/me")
            .insert_header(("Authorization", StubAccessService::TOKEN));

        let (status, body) = send(&service, request).await;

        assert_eq!(status, 200);
        let data = &body["data"];
        assert_eq!(
            data["id"],
            service.caller.account.id().as_uuid().to_string()
        );
        assert_eq!(data["email"], "caller@example.com");
        assert_eq!(data["role"], "owner");
        assert_eq!(data["status"], "active");
    }

    #[actix_web::test]
    async fn me_without_a_token_is_401() {
        let service = StubAccessService::owner(Outcome::Succeeds);

        let (status, _) = send(&service, TestRequest::get().uri("/api/v1/admin/me")).await;

        assert_eq!(status, 401);
    }

    #[actix_web::test]
    async fn me_with_a_refused_token_is_401() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let request = TestRequest::get()
            .uri("/api/v1/admin/me")
            .insert_header(("Authorization", "Bearer expired"));

        let (status, _) = send(&service, request).await;

        assert_eq!(status, 401);
    }
}
