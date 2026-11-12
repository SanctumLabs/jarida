use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::inbound::http::admin::handlers::caller::{account_id, authenticate};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{HttpResponse, web};

/// Sends an Invited Account a fresh Invite, for an Owner. The `InviteAdminError` conversion is
/// next to the invite handler.
pub async fn resend_invite<A: AuthenticationServicePort + AdminServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
) -> Result<HttpResponse, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = account_id(&id)?;
    access_service.resend_invite(&caller, &id).await?;

    Ok(HttpResponse::NoContent().finish())
}

#[cfg(test)]
mod tests {
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    fn post_resend(id: &str) -> TestRequest {
        TestRequest::post()
            .uri(&format!("/api/v1/admin/accounts/{id}/invite"))
            .insert_header(("Authorization", StubAccessService::TOKEN))
    }

    #[actix_web::test]
    async fn resending_is_204() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let id = AccountId::new();

        let (status, _) = send(&service, post_resend(&id.as_uuid().to_string())).await;

        assert_eq!(status, 204);
        assert_eq!(service.calls(), [format!("resend_invite {}", id.as_uuid())]);
    }

    #[actix_web::test]
    async fn resending_for_an_unknown_account_is_404() {
        let service = StubAccessService::owner(Outcome::NotFound);

        let (status, _) = send(
            &service,
            post_resend(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn resending_for_an_active_account_is_409() {
        let service = StubAccessService::owner(Outcome::AlreadyActive);

        let (status, _) = send(
            &service,
            post_resend(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn resending_as_an_admin_is_403() {
        let service = StubAccessService::owner(Outcome::Forbidden);

        let (status, _) = send(
            &service,
            post_resend(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 403);
    }
}
