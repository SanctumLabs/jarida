use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::PublishNewsletterError;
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

impl From<PublishNewsletterError> for ApiError {
    fn from(e: PublishNewsletterError) -> Self {
        match e {
            PublishNewsletterError::Forbidden => Self::Forbidden(e.to_string()),
            PublishNewsletterError::NotFound => Self::NotFound(e.to_string()),
            PublishNewsletterError::Deleted => Self::Conflict(e.to_string()),
            PublishNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// Makes a Draft Newsletter Published.
#[tracing::instrument(name = "Publish newsletter request", skip_all)]
pub async fn publish_newsletter<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.publish(&caller, &id).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        AdminNewsletterResponseDto::new(&newsletter, newsletter_service.as_ref(), Utc::now()),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, STUB_CAUSE, StubNewsletterService, newsletter_fixture, send_newsletters,
        signed_in,
    };
    use actix_web::test::TestRequest;

    fn publish(id: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!("/api/v1/admin/newsletters/{id}/publish")),
            None,
        )
    }

    #[actix_web::test]
    async fn publishing_returns_the_published_newsletter() {
        let draft = newsletter_fixture("Drafty", NewsletterStatus::Draft, None, None);
        let id = draft.id().as_uuid();
        let service = StubNewsletterService::new(vec![draft]);

        let (status, body) = send_newsletters(&service, publish(&id.to_string())).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["id"], id.to_string());
        assert_eq!(body["data"]["status"], "published");
        assert!(body["data"]["published_at"].is_string(), "{body}");
        assert_eq!(service.calls(), [format!("publish {id}")]);
    }

    #[actix_web::test]
    async fn publishing_an_unknown_newsletter_is_404() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotFound, Vec::new());

        let (status, _) =
            send_newsletters(&service, publish(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn publishing_a_deleted_newsletter_is_409() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Deleted, Vec::new());

        let (status, _) =
            send_newsletters(&service, publish(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) =
            send_newsletters(&service, publish(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn a_malformed_id_is_404_and_publishes_nothing() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = send_newsletters(&service, publish("not-a-uuid")).await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Fails, Vec::new());

        let (status, body) =
            send_newsletters(&service, publish(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 500);
        assert!(!body.to_string().contains(STUB_CAUSE), "{body}");
    }
}
