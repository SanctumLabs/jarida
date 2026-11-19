use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::newsletters::handlers::dto::newsletter_dto::NewsletterResponseDto;
use crate::inbound::http::newsletters::handlers::{newsletter_id, newsletter_not_found};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// One Published Newsletter. A Draft, a Deleted, an unknown and a malformed id are all `404`, so
/// the public cannot tell them apart.
#[tracing::instrument(name = "Get newsletter request", skip_all)]
pub async fn get_newsletter<N: NewsletterServicePort>(
    id: web::Path<String>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<NewsletterResponseDto>, ApiError> {
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service
        .get_published(&id)
        .await?
        .ok_or_else(newsletter_not_found)?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        NewsletterResponseDto::new(&newsletter, newsletter_service.as_ref()),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        StubNewsletterService, get_public, newsletter_fixture,
    };
    use serde_json::json;

    #[actix_web::test]
    async fn a_published_newsletter_is_returned_with_its_image_urls() {
        let published = newsletter_fixture(
            "Dispatches",
            NewsletterStatus::Published,
            Some("newsletters/n/icon/1"),
            None,
        );
        let id = published.id().as_uuid();
        let service = StubNewsletterService::new(vec![published]);

        let (status, body) = get_public(&service, &format!("/api/v1/newsletters/{id}")).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["id"], id.to_string());
        assert_eq!(body["data"]["name"], "Dispatches");
        assert_eq!(
            body["data"]["icon_url"],
            format!("{}/newsletters/n/icon/1", StubNewsletterService::CDN)
        );
        assert_eq!(body["data"]["banner_url"], json!(null));
    }

    /// Draft, Deleted and unknown Newsletters look the same to the public.
    #[actix_web::test]
    async fn a_draft_or_deleted_newsletter_is_404() {
        let draft = newsletter_fixture("Draft", NewsletterStatus::Draft, None, None);
        let deleted = newsletter_fixture("Gone", NewsletterStatus::Deleted, None, None);
        let ids = [
            draft.id().as_uuid(),
            deleted.id().as_uuid(),
            uuid::Uuid::new_v4(),
        ];
        let service = StubNewsletterService::new(vec![draft, deleted]);

        for id in ids {
            let (status, body) = get_public(&service, &format!("/api/v1/newsletters/{id}")).await;
            assert_eq!(status, 404, "{id}");
            assert_eq!(body["data"]["message"], "newsletter not found");
        }
    }

    #[actix_web::test]
    async fn a_malformed_newsletter_id_is_404() {
        let service = StubNewsletterService::new(Vec::new());

        for id in ["not-a-uuid", "123", "6f1c3d1e-8a4b-4c55-9a0e"] {
            let (status, _) = get_public(&service, &format!("/api/v1/newsletters/{id}")).await;
            assert_eq!(status, 404, "{id}");
        }
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let (status, body) = get_public(
            &StubNewsletterService::failing(),
            "/api/v1/newsletters/6f1c3d1e-8a4b-4c55-9a0e-3b1f2c4d5e6f",
        )
        .await;

        assert_eq!(status, 500);
        assert!(!body.to_string().contains("connection refused"), "{body}");
    }
}
