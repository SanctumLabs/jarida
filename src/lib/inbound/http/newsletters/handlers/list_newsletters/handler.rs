use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::newsletters::handlers::dto::newsletter_dto::NewsletterResponseDto;
use crate::inbound::http::newsletters::handlers::list_newsletters::list_newsletters_request_dto::{
    ListNewslettersRequestDto, ParseListNewslettersHttpRequestError,
};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseListNewslettersHttpRequestError> for ApiError {
    fn from(e: ParseListNewslettersHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// The Published Newsletters on one page, the most recently Published first.
#[tracing::instrument(name = "List newsletters request", skip_all)]
pub async fn list_newsletters<N: NewsletterServicePort>(
    query: web::Query<ListNewslettersRequestDto>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<Vec<NewsletterResponseDto>>, ApiError> {
    let page = query.try_into_domain()?;
    let newsletters = newsletter_service.list_published(page).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        newsletters
            .iter()
            .map(|newsletter| NewsletterResponseDto::new(newsletter, newsletter_service.as_ref()))
            .collect(),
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
    async fn the_public_list_returns_published_newsletters_with_image_urls() {
        let service = StubNewsletterService::new(vec![
            newsletter_fixture(
                "Dispatches",
                NewsletterStatus::Published,
                Some("newsletters/n/icon/1"),
                Some("newsletters/n/banner/2"),
            ),
            newsletter_fixture("Quiet", NewsletterStatus::Published, None, None),
            newsletter_fixture("Unreleased", NewsletterStatus::Draft, None, None),
        ]);

        let (status, body) = get_public(&service, "/api/v1/newsletters").await;

        assert_eq!(status, 200);
        let listed = body["data"].as_array().unwrap();
        assert_eq!(listed.len(), 2, "{body}");
        let first = &listed[0];
        assert_eq!(first["name"], "Dispatches");
        assert_eq!(first["slug"], "dispatches");
        assert_eq!(first["description"], "Notes on writing");
        assert_eq!(
            first["id"],
            service.newsletters[0].id().as_uuid().to_string()
        );
        assert_eq!(
            first["icon_url"],
            format!("{}/newsletters/n/icon/1", StubNewsletterService::CDN)
        );
        assert_eq!(
            first["banner_url"],
            format!("{}/newsletters/n/banner/2", StubNewsletterService::CDN)
        );
        assert_eq!(listed[1]["icon_url"], json!(null));
        assert_eq!(listed[1]["banner_url"], json!(null));
        let mut fields: Vec<_> = first.as_object().unwrap().keys().cloned().collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "banner_url",
                "description",
                "icon_url",
                "id",
                "name",
                "slug"
            ]
        );
    }

    #[actix_web::test]
    async fn the_first_page_of_twenty_is_the_default() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, body) = get_public(&service, "/api/v1/newsletters").await;

        assert_eq!(status, 200);
        assert_eq!(body["data"], json!([]));
        let pages = service.pages();
        assert_eq!((pages[0].number(), pages[0].per_page()), (1, 20));
    }

    #[actix_web::test]
    async fn the_query_chooses_the_page() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = get_public(&service, "/api/v1/newsletters?page=3&per_page=100").await;

        assert_eq!(status, 200);
        let pages = service.pages();
        assert_eq!((pages[0].number(), pages[0].per_page()), (3, 100));
    }

    #[actix_web::test]
    async fn per_page_over_one_hundred_is_400() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, body) = get_public(&service, "/api/v1/newsletters?per_page=101").await;

        assert_eq!(status, 400);
        assert!(
            body["data"]["message"]
                .as_str()
                .unwrap()
                .contains("between 1 and 100"),
            "{body}"
        );
        assert!(service.pages().is_empty());
    }

    #[actix_web::test]
    async fn a_page_or_per_page_out_of_range_or_not_a_number_is_400() {
        let service = StubNewsletterService::new(Vec::new());

        for query in ["page=0", "per_page=0", "page=-1", "page=x", "per_page="] {
            let (status, _) = get_public(&service, &format!("/api/v1/newsletters?{query}")).await;
            assert_eq!(status, 400, "{query}");
        }
        assert!(service.pages().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let (status, body) =
            get_public(&StubNewsletterService::failing(), "/api/v1/newsletters").await;

        assert_eq!(status, 500);
        assert!(!body.to_string().contains("connection refused"), "{body}");
    }
}
