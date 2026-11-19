use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::RemoveImageError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::admin::newsletters::handlers::image_kind;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<RemoveImageError> for ApiError {
    fn from(e: RemoveImageError) -> Self {
        match e {
            RemoveImageError::Forbidden => Self::Forbidden(e.to_string()),
            RemoveImageError::NotFound => Self::NotFound(e.to_string()),
            RemoveImageError::Deleted => Self::Conflict(e.to_string()),
            RemoveImageError::Unknown(cause) => cause.into(),
        }
    }
}

/// Clears the Icon or Banner of a Newsletter.
#[tracing::instrument(name = "Remove image request", skip_all)]
pub async fn remove_image<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    path: web::Path<(String, String)>,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let (id, kind) = path.into_inner();
    let kind = image_kind(&kind)?;
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.remove_image(&caller, &id, kind).await?;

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
    use serde_json::json;

    fn remove(id: &str, kind: &str) -> TestRequest {
        signed_in(
            TestRequest::delete().uri(&format!("/api/v1/admin/newsletters/{id}/images/{kind}")),
            None,
        )
    }

    #[actix_web::test]
    async fn removing_returns_the_newsletter() {
        let bare = newsletter_fixture("Bare", NewsletterStatus::Draft, None, None);
        let id = bare.id().as_uuid();
        let service = StubNewsletterService::new(vec![bare]);

        let (status, body) = send_newsletters(&service, remove(&id.to_string(), "banner")).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["banner_url"], json!(null));
        assert_eq!(service.calls(), [format!("remove_image {id} banner")]);
    }

    #[actix_web::test]
    async fn an_unknown_image_kind_is_404() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) =
            send_newsletters(&service, remove(&uuid::Uuid::new_v4().to_string(), "logo")).await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn the_refusals_map_to_their_statuses() {
        for (outcome, expected) in [
            (NewsletterOutcome::Deleted, 409),
            (NewsletterOutcome::NotFound, 404),
            (NewsletterOutcome::Forbidden, 403),
        ] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, _) =
                send_newsletters(&service, remove(&uuid::Uuid::new_v4().to_string(), "icon")).await;

            assert_eq!(status, expected, "{outcome:?}");
        }
    }
}
