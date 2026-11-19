use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::DeleteNewsletterError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<DeleteNewsletterError> for ApiError {
    fn from(e: DeleteNewsletterError) -> Self {
        match e {
            DeleteNewsletterError::Forbidden => Self::Forbidden(e.to_string()),
            DeleteNewsletterError::NotFound => Self::NotFound(e.to_string()),
            DeleteNewsletterError::AlreadyDeleted => Self::Conflict(e.to_string()),
            DeleteNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// Deletes a Newsletter, starting its Restore Window. The answer says until when it can be
/// restored.
#[tracing::instrument(name = "Delete newsletter request", skip_all)]
pub async fn delete_newsletter<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.delete(&caller, &id).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        AdminNewsletterResponseDto::new(&newsletter, newsletter_service.as_ref(), Utc::now()),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, StubNewsletterService, newsletter_fixture, send_newsletters, signed_in,
    };
    use actix_web::test::TestRequest;

    fn delete(id: &str) -> TestRequest {
        signed_in(
            TestRequest::delete().uri(&format!("/api/v1/admin/newsletters/{id}")),
            None,
        )
    }

    #[actix_web::test]
    async fn delete_returns_restorable_until() {
        let live = newsletter_fixture("Live", NewsletterStatus::Published, None, None);
        let id = live.id().as_uuid();
        let service = StubNewsletterService::new(vec![live]);

        let (status, body) = send_newsletters(&service, delete(&id.to_string())).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["status"], "deleted");
        assert_eq!(body["data"]["permanently_deleted"], false);
        let deleted_at: chrono::DateTime<chrono::Utc> = body["data"]["deleted_at"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let until: chrono::DateTime<chrono::Utc> = body["data"]["restorable_until"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(until - deleted_at, chrono::TimeDelta::days(30));
        assert_eq!(service.calls(), [format!("delete {id}")]);
    }

    #[actix_web::test]
    async fn deleting_a_deleted_newsletter_is_409() {
        let service = StubNewsletterService::admin(NewsletterOutcome::AlreadyDeleted, Vec::new());

        let (status, _) =
            send_newsletters(&service, delete(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn deleting_an_unknown_newsletter_is_404() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotFound, Vec::new());

        let (status, _) =
            send_newsletters(&service, delete(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) =
            send_newsletters(&service, delete(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 403);
    }
}
