use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::admin::RemoveAccountError;
use crate::inbound::http::admin::handlers::caller::{account_id, authenticate};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::{HttpResponse, web};

impl From<RemoveAccountError> for ApiError {
    fn from(e: RemoveAccountError) -> Self {
        match e {
            RemoveAccountError::Forbidden => Self::Forbidden(e.to_string()),
            RemoveAccountError::NotFound => Self::NotFound(e.to_string()),
            RemoveAccountError::LastOwner => Self::Conflict(e.to_string()),
            RemoveAccountError::Unknown(cause) => cause.into(),
        }
    }
}

/// Removes an Account, for an Owner.
pub async fn remove_account<A: AuthenticationServicePort + AdminServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
) -> Result<HttpResponse, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = account_id(&id)?;
    access_service.remove_account(&caller, &id).await?;

    Ok(HttpResponse::NoContent().finish())
}

#[cfg(test)]
mod tests {
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{Outcome, StubAccessService, send};
    use actix_web::test::TestRequest;

    fn delete_account(id: &str) -> TestRequest {
        TestRequest::delete()
            .uri(&format!("/api/v1/admin/accounts/{id}"))
            .insert_header(("Authorization", StubAccessService::TOKEN))
    }

    #[actix_web::test]
    async fn removing_is_204() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let id = AccountId::new();

        let (status, _) = send(&service, delete_account(&id.as_uuid().to_string())).await;

        assert_eq!(status, 204);
        assert_eq!(
            service.calls(),
            [format!("remove_account {}", id.as_uuid())]
        );
    }

    #[actix_web::test]
    async fn removing_the_last_owner_is_409() {
        let service = StubAccessService::owner(Outcome::LastOwner);

        let (status, _) = send(
            &service,
            delete_account(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn removing_an_unknown_account_is_404() {
        let service = StubAccessService::owner(Outcome::NotFound);

        let (status, _) = send(
            &service,
            delete_account(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn removing_as_an_admin_is_403() {
        let service = StubAccessService::owner(Outcome::Forbidden);

        let (status, _) = send(
            &service,
            delete_account(&AccountId::new().as_uuid().to_string()),
        )
        .await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn a_malformed_account_id_is_404() {
        let service = StubAccessService::owner(Outcome::Succeeds);

        let (status, _) = send(&service, delete_account("not-a-uuid")).await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_malformed_account_id_without_a_token_is_401() {
        let service = StubAccessService::owner(Outcome::Succeeds);
        let request = TestRequest::delete().uri("/api/v1/admin/accounts/not-a-uuid");

        let (status, _) = send(&service, request).await;

        assert_eq!(status, 401);
    }
}
