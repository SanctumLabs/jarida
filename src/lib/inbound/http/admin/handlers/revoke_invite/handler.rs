use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::admin::RevokeInviteError;
use crate::inbound::http::admin::handlers::caller::{account_id, authenticate};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{HttpResponse, web};

impl From<RevokeInviteError> for ApiError {
    fn from(e: RevokeInviteError) -> Self {
        match e {
            RevokeInviteError::Forbidden => Self::Forbidden(e.to_string()),
            RevokeInviteError::NotFound => Self::NotFound(e.to_string()),
            RevokeInviteError::Unknown(cause) => cause.into(),
        }
    }
}

/// Cancels the open Invite of an Invited Account, for an Owner.
pub async fn revoke_invite<A: AuthenticationServicePort + AdminServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
) -> Result<HttpResponse, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = account_id(&id)?;
    access_service.revoke_invite(&caller, &id).await?;

    Ok(HttpResponse::NoContent().finish())
}

#[cfg(test)]
mod tests {
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    fn delete_invite(id: &str) -> TestRequest {
        TestRequest::delete()
            .uri(&format!("/api/v1/admin/accounts/{id}/invite"))
            .insert_header(("Authorization", StubAccessService::TOKEN))
    }

    #[actix_web::test]
    async fn revoking_is_204() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let id = AccountId::new();

        let (status, _) = send(&service, delete_invite(&id.as_uuid().to_string())).await;

        assert_eq!(status, 204);
        assert_eq!(service.calls(), [format!("revoke_invite {}", id.as_uuid())]);
    }

    #[actix_web::test]
    async fn revoking_for_an_unknown_account_is_404() {
        let service = StubAccessService::owner(Outcome::NotFound);

        let (status, _) = send(
            &service,
            delete_invite(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn revoking_as_an_admin_is_403() {
        let service = StubAccessService::owner(Outcome::Forbidden);

        let (status, _) = send(
            &service,
            delete_invite(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 403);
    }
}
