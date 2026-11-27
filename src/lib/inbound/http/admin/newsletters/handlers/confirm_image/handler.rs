use crate::domain::newsletter::ports::dto::newsletter::ConfirmImageError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::values::object_key::ObjectKeyError;
use crate::inbound::http::admin::newsletters::handlers::confirm_image::confirm_image_request_dto::ConfirmImageRequestDto;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::admin::newsletters::handlers::image_kind;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<ObjectKeyError> for ApiError {
    fn from(e: ObjectKeyError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<ConfirmImageError> for ApiError {
    fn from(e: ConfirmImageError) -> Self {
        match e {
            ConfirmImageError::Forbidden | ConfirmImageError::NotReviewed => {
                Self::Forbidden(e.to_string())
            }
            ConfirmImageError::NotFound => Self::NotFound(e.to_string()),
            ConfirmImageError::Deleted => Self::Conflict(e.to_string()),
            ConfirmImageError::NotPending => Self::BadRequest(e.to_string()),
            ConfirmImageError::Invalid(reason) => Self::BadRequest(reason),
            ConfirmImageError::Unknown(cause) => cause.into(),
        }
    }
}

/// Makes an uploaded object the Icon or Banner of a Newsletter.
#[tracing::instrument(name = "Confirm image request", skip_all)]
pub async fn confirm_image<N: NewsletterServicePort>(
    Caller(caller): Caller,
    path: web::Path<(String, String)>,
    request: web::Json<ConfirmImageRequestDto>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let (id, kind) = path.into_inner();
    let kind = image_kind(&kind)?;
    let id = newsletter_id(&id)?;
    let key = request.try_into_domain()?;
    let newsletter = newsletter_service
        .confirm_image(&caller, &id, kind, key)
        .await?;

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

    fn confirm(id: &str, kind: &str, body: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!("/api/v1/admin/newsletters/{id}/images/{kind}")),
            Some(body),
        )
    }

    const KEY: &str = r#"{"object_key":"newsletters/n/icon/u"}"#;

    #[actix_web::test]
    async fn confirming_returns_the_newsletter_with_its_image() {
        let with_icon = newsletter_fixture(
            "Pictured",
            NewsletterStatus::Draft,
            Some("newsletters/n/icon/u"),
            None,
        );
        let id = with_icon.id().as_uuid();
        let service = StubNewsletterService::new(vec![with_icon]);

        let (status, body) =
            send_newsletters(&service, confirm(&id.to_string(), "icon", KEY)).await;

        assert_eq!(status, 200);
        assert_eq!(
            body["data"]["icon_url"],
            format!("{}/newsletters/n/icon/u", StubNewsletterService::CDN)
        );
        assert_eq!(
            service.calls(),
            [format!("confirm_image {id} icon newsletters/n/icon/u")]
        );
    }

    #[actix_web::test]
    async fn confirming_an_invalid_image_is_400_with_the_reason() {
        let service = StubNewsletterService::admin(
            NewsletterOutcome::Invalid("the file is not a PNG, JPEG or WebP image".to_string()),
            Vec::new(),
        );

        let (status, body) = send_newsletters(
            &service,
            confirm(&uuid::Uuid::new_v4().to_string(), "icon", KEY),
        )
        .await;

        assert_eq!(status, 400);
        assert_eq!(
            body["data"]["message"],
            "the file is not a PNG, JPEG or WebP image"
        );
    }

    #[actix_web::test]
    async fn confirming_an_upload_that_is_not_pending_is_400() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotPending, Vec::new());

        let (status, _) = send_newsletters(
            &service,
            confirm(&uuid::Uuid::new_v4().to_string(), "icon", KEY),
        )
        .await;

        assert_eq!(status, 400);
    }

    #[actix_web::test]
    async fn a_blank_key_is_400_and_confirms_nothing() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = send_newsletters(
            &service,
            confirm(
                &uuid::Uuid::new_v4().to_string(),
                "icon",
                r#"{"object_key":" "}"#,
            ),
        )
        .await;

        assert_eq!(status, 400);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_image_kind_is_404() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = send_newsletters(
            &service,
            confirm(&uuid::Uuid::new_v4().to_string(), "logo", KEY),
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
            confirm(&uuid::Uuid::new_v4().to_string(), "banner", KEY),
        )
        .await;

        assert_eq!(status, 403);
        assert_eq!(
            body["data"]["message"],
            "your publisher profile must be reviewed before you can upload images"
        );
    }

    #[actix_web::test]
    async fn the_other_refusals_map_to_their_statuses() {
        for (outcome, expected) in [
            (NewsletterOutcome::Deleted, 409),
            (NewsletterOutcome::NotFound, 404),
            (NewsletterOutcome::Forbidden, 403),
            (NewsletterOutcome::Fails, 500),
        ] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, body) = send_newsletters(
                &service,
                confirm(&uuid::Uuid::new_v4().to_string(), "banner", KEY),
            )
            .await;

            assert_eq!(status, expected, "{outcome:?}");
            assert!(!body.to_string().contains(STUB_CAUSE), "{body}");
        }
    }
}
