use crate::domain::newsletter::ports::dto::newsletter::RestoreNewsletterError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<RestoreNewsletterError> for ApiError {
    fn from(e: RestoreNewsletterError) -> Self {
        match e {
            RestoreNewsletterError::Forbidden | RestoreNewsletterError::NotVerified => {
                Self::Forbidden(e.to_string())
            }
            RestoreNewsletterError::NotFound => Self::NotFound(e.to_string()),
            RestoreNewsletterError::NotDeleted => Self::Conflict(e.to_string()),
            RestoreNewsletterError::PermanentlyDeleted => Self::Gone(e.to_string()),
            RestoreNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// Restores a Deleted Newsletter within its Restore Window.
#[tracing::instrument(name = "Restore newsletter request", skip_all)]
pub async fn restore_newsletter<N: NewsletterServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.restore(&caller, &id).await?;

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

    fn restore(id: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!("/api/v1/admin/newsletters/{id}/restore")),
            None,
        )
    }

    #[actix_web::test]
    async fn restoring_returns_the_restored_newsletter() {
        let live = newsletter_fixture("Back", NewsletterStatus::Published, None, None);
        let id = live.id().as_uuid();
        let service = StubNewsletterService::new(vec![live]);

        let (status, body) = send_newsletters(&service, restore(&id.to_string())).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["status"], "published");
        assert_eq!(service.calls(), [format!("restore {id}")]);
    }

    #[actix_web::test]
    async fn restoring_after_the_window_is_410() {
        let service =
            StubNewsletterService::admin(NewsletterOutcome::PermanentlyDeleted, Vec::new());

        let (status, body) =
            send_newsletters(&service, restore(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 410);
        assert!(
            body["data"]["message"]
                .as_str()
                .unwrap()
                .contains("permanently"),
            "{body}"
        );
    }

    #[actix_web::test]
    async fn restoring_a_newsletter_that_is_not_deleted_is_409() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotDeleted, Vec::new());

        let (status, _) =
            send_newsletters(&service, restore(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn restoring_an_unknown_newsletter_is_404() {
        let service = StubNewsletterService::admin(NewsletterOutcome::NotFound, Vec::new());

        let (status, _) =
            send_newsletters(&service, restore(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn a_refusal_says_why_with_403() {
        for (outcome, message) in [
            (
                NewsletterOutcome::NotVerified,
                "your publisher profile must be verified first",
            ),
            (
                NewsletterOutcome::Forbidden,
                "your publisher profile does not allow changes",
            ),
        ] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, body) =
                send_newsletters(&service, restore(&uuid::Uuid::new_v4().to_string())).await;

            assert_eq!(status, 403, "{outcome:?}");
            assert_eq!(body["data"]["message"], message, "{outcome:?}");
        }
    }
}
