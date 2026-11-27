use crate::domain::newsletter::ports::dto::newsletter::ImageUploadError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::admin::newsletters::handlers::dto::image_upload_dto::ImageUploadResponseDto;
use crate::inbound::http::admin::newsletters::handlers::image_kind;
use crate::inbound::http::admin::newsletters::handlers::start_image_upload::start_image_upload_request_dto::{
    ParseStartImageUploadHttpRequestError, StartImageUploadRequestDto,
};
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseStartImageUploadHttpRequestError> for ApiError {
    fn from(e: ParseStartImageUploadHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<ImageUploadError> for ApiError {
    fn from(e: ImageUploadError) -> Self {
        match e {
            ImageUploadError::Forbidden | ImageUploadError::NotReviewed => {
                Self::Forbidden(e.to_string())
            }
            ImageUploadError::NotFound => Self::NotFound(e.to_string()),
            ImageUploadError::Deleted => Self::Conflict(e.to_string()),
            ImageUploadError::TooLarge | ImageUploadError::Empty => Self::BadRequest(e.to_string()),
            ImageUploadError::Unknown(cause) => cause.into(),
        }
    }
}

/// Starts uploading the Icon or Banner of a Newsletter: answers with the pre-signed request the
/// client makes to object storage.
#[tracing::instrument(name = "Start image upload request", skip_all)]
pub async fn start_image_upload<N: NewsletterServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    request: web::Json<StartImageUploadRequestDto>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<ImageUploadResponseDto>, ApiError> {
    let (id, kind) = path.into_inner();
    let kind = image_kind(&kind)?;
    let id = newsletter_id(&id)?;
    let (content_type, size) = request.try_into_domain(kind)?;
    let upload = newsletter_service
        .start_image_upload(&caller, &id, kind, content_type, size.bytes())
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::CREATED,
        ImageUploadResponseDto::from(&upload),
    ))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{
        NewsletterOutcome, StubNewsletterService, send_newsletters, signed_in,
    };
    use actix_web::test::TestRequest;
    use serde_json::json;

    fn start(id: &str, kind: &str, body: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!(
                "/api/v1/admin/newsletters/{id}/images/{kind}/uploads"
            )),
            Some(body),
        )
    }

    const PNG: &str = r#"{"content_type":"image/png","size_bytes":2048}"#;

    #[actix_web::test]
    async fn starting_an_upload_returns_the_presigned_request() {
        let service = StubNewsletterService::new(Vec::new());
        let id = uuid::Uuid::new_v4();

        let (status, body) = send_newsletters(&service, start(&id.to_string(), "icon", PNG)).await;

        assert_eq!(status, 201);
        assert_eq!(body["data"]["object_key"], "newsletters/n/icon/u");
        assert_eq!(body["data"]["url"], "https://storage.test/upload");
        assert_eq!(body["data"]["method"], "PUT");
        assert_eq!(
            body["data"]["headers"],
            json!({"content-type": "image/png"})
        );
        assert!(body["data"]["expires_at"].is_string(), "{body}");
        assert_eq!(
            service.calls(),
            [format!("start_image_upload {id} icon image/png 2048")]
        );
    }

    #[actix_web::test]
    async fn an_svg_upload_is_400() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, body) = send_newsletters(
            &service,
            start(
                &uuid::Uuid::new_v4().to_string(),
                "icon",
                r#"{"content_type":"image/svg+xml","size_bytes":10}"#,
            ),
        )
        .await;

        assert_eq!(status, 400);
        assert!(body.to_string().contains("image/svg+xml"), "{body}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_size_the_kind_does_not_allow_is_400_and_starts_nothing() {
        let service = StubNewsletterService::new(Vec::new());
        let id = uuid::Uuid::new_v4().to_string();

        for (kind, size) in [("icon", 1_048_577_u64), ("banner", 5_242_881), ("icon", 0)] {
            let body = format!(r#"{{"content_type":"image/png","size_bytes":{size}}}"#);
            let (status, _) = send_newsletters(&service, start(&id, kind, &body)).await;
            assert_eq!(status, 400, "{kind} {size}");
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn the_service_refusing_a_size_is_400_with_its_reason() {
        for outcome in [NewsletterOutcome::TooLarge, NewsletterOutcome::Empty] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, body) = send_newsletters(
                &service,
                start(&uuid::Uuid::new_v4().to_string(), "icon", PNG),
            )
            .await;

            assert_eq!(status, 400, "{outcome:?}");
            assert!(body["data"]["message"].is_string(), "{body}");
        }
    }

    #[actix_web::test]
    async fn an_unknown_image_kind_is_404() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = send_newsletters(
            &service,
            start(&uuid::Uuid::new_v4().to_string(), "logo", PNG),
        )
        .await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unreviewed_publisher_is_403_saying_why() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotReviewed, Vec::new());

        let (status, body) = send_newsletters(
            &service,
            start(&uuid::Uuid::new_v4().to_string(), "icon", PNG),
        )
        .await;

        assert_eq!(status, 403);
        assert_eq!(
            body["data"]["message"],
            "your publisher profile must be reviewed before you can upload images"
        );
    }

    #[actix_web::test]
    async fn a_deleted_newsletter_is_409_and_an_unknown_one_404() {
        for (outcome, expected) in [
            (NewsletterOutcome::Deleted, 409),
            (NewsletterOutcome::NotFound, 404),
            (NewsletterOutcome::Forbidden, 403),
        ] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, _) = send_newsletters(
                &service,
                start(&uuid::Uuid::new_v4().to_string(), "banner", PNG),
            )
            .await;

            assert_eq!(status, expected, "{outcome:?}");
        }
    }
}
