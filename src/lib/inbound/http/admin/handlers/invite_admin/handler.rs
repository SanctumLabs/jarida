use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::dto::admin::InviteAdminError;
use crate::domain::shared::values::email::EmailAddressError;
use crate::inbound::http::admin::handlers::dto::account_response_dto::AccountResponseDto;
use crate::inbound::http::admin::handlers::invite_admin::invite_admin_request_dto::InviteAdminRequestDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<InviteAdminError> for ApiError {
    fn from(e: InviteAdminError) -> Self {
        match e {
            InviteAdminError::Forbidden => Self::Forbidden(e.to_string()),
            InviteAdminError::AlreadyActive
            | InviteAdminError::IsPublisher
            | InviteAdminError::SignUpPending => Self::Conflict(e.to_string()),
            InviteAdminError::NotFound => Self::NotFound(e.to_string()),
            InviteAdminError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<EmailAddressError> for ApiError {
    fn from(e: EmailAddressError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// Invites an Email Address to be an Admin, for an Owner.
pub async fn invite_admin<A: AdminServicePort>(
    Caller(caller): Caller,
    request: web::Json<InviteAdminRequestDto>,
    access_service: web::Data<A>,
) -> Result<ApiSuccess<AccountResponseDto>, ApiError> {
    let email = request.try_into_domain()?;
    let account = access_service.invite_admin(&caller, &email).await?;

    Ok(ApiSuccess::new(
        StatusCode::CREATED,
        AccountResponseDto::from(&account),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::Role;
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    fn post_invite(body: &str) -> TestRequest {
        TestRequest::post()
            .uri("/api/v1/admin/accounts")
            .insert_header(("Authorization", StubAccessService::TOKEN))
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body.to_string())
    }

    #[actix_web::test]
    async fn inviting_returns_201_with_an_invited_account() {
        let service = StubAccessService::owner(Outcome::Succeeds);

        let (status, body) = send(&service, post_invite(r#"{"email":"new@example.com"}"#)).await;

        assert_eq!(status, 201);
        assert_eq!(body["data"]["email"], "new@example.com");
        assert_eq!(body["data"]["role"], "admin");
        assert_eq!(body["data"]["status"], "invited");
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn inviting_an_active_email_is_409() {
        let service = StubAccessService::owner(Outcome::AlreadyActive);

        let (status, _) = send(&service, post_invite(r#"{"email":"new@example.com"}"#)).await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn inviting_a_publishers_email_is_409_with_why() {
        let service = StubAccessService::owner(Outcome::IsPublisher);

        let (status, body) = send(&service, post_invite(r#"{"email":"ada@example.com"}"#)).await;

        assert_eq!(status, 409);
        assert_eq!(
            body["data"]["message"],
            "this address belongs to a publisher account and cannot be invited as an admin"
        );
    }

    #[actix_web::test]
    async fn inviting_an_address_with_a_live_sign_up_link_is_409_with_why() {
        let service = StubAccessService::owner(Outcome::SignUpPending);

        let (status, body) = send(&service, post_invite(r#"{"email":"ada@example.com"}"#)).await;

        assert_eq!(status, 409);
        assert_eq!(
            body["data"]["message"],
            "this address has a pending publisher sign-up; try again after its link expires"
        );
    }

    #[actix_web::test]
    async fn an_admin_inviting_is_403() {
        let service = StubAccessService::new(Role::Admin, Outcome::Forbidden);

        let (status, _) = send(&service, post_invite(r#"{"email":"new@example.com"}"#)).await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn a_malformed_email_is_400_and_invites_nobody() {
        let service = StubAccessService::owner(Outcome::Succeeds);

        let (status, body) = send(&service, post_invite(r#"{"email":"not-an-email"}"#)).await;

        assert_eq!(status, 400);
        assert!(body.to_string().contains("email"), "{body}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn inviting_without_a_token_is_401_and_invites_nobody() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let request = TestRequest::post()
            .uri("/api/v1/admin/accounts")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(r#"{"email":"new@example.com"}"#);

        let (status, _) = send(&service, request).await;

        assert_eq!(status, 401);
        assert!(service.calls().is_empty());
    }
}
