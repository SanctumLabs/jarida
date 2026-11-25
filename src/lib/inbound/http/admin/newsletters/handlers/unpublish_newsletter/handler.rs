use crate::domain::newsletter::ports::dto::newsletter::UnpublishError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<UnpublishError> for ApiError {
    fn from(e: UnpublishError) -> Self {
        match e {
            UnpublishError::NotFound => Self::NotFound(e.to_string()),
            UnpublishError::Forbidden | UnpublishError::NotVerified => {
                Self::Forbidden(e.to_string())
            }
            UnpublishError::NotPublished => Self::Conflict(e.to_string()),
            UnpublishError::Unknown(cause) => cause.into(),
        }
    }
}

/// Takes a Published Newsletter down: it is Unpublished, keeps its Subscribers, and can be
/// Published again. Unpublishing an Unpublished Newsletter changes nothing and answers the same.
/// Mounted under both the admin and the Publisher scopes; the service decides who may.
#[tracing::instrument(name = "Unpublish newsletter request", skip_all)]
pub async fn unpublish_newsletter<N: NewsletterServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.unpublish(&caller, &id).await?;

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

    fn unpublish(id: &str) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!("/api/v1/admin/newsletters/{id}/unpublish")),
            None,
        )
    }

    #[actix_web::test]
    async fn unpublish_answers_200_then_200_again() {
        let live = newsletter_fixture("Live", NewsletterStatus::Published, None, None);
        let id = live.id().as_uuid().to_string();
        let service = StubNewsletterService::new(vec![live]);

        let (first, body) = send_newsletters(&service, unpublish(&id)).await;
        assert_eq!(first, 200, "{body}");
        assert_eq!(body["data"]["status"], "unpublished");

        // The stub keeps no state, so the second request meets an Unpublished Newsletter as
        // the real service would after the first.
        let down = newsletter_fixture("Down", NewsletterStatus::Unpublished, None, None);
        let down_id = down.id().as_uuid().to_string();
        let service = StubNewsletterService::new(vec![down]);
        let (again, body) = send_newsletters(&service, unpublish(&down_id)).await;
        assert_eq!(again, 200, "{body}");
        assert_eq!(body["data"]["status"], "unpublished");
        assert_eq!(service.calls(), [format!("unpublish {down_id}")]);
    }

    #[actix_web::test]
    async fn unpublishing_a_draft_is_409() {
        for status in [NewsletterStatus::Draft, NewsletterStatus::Deleted] {
            let newsletter = newsletter_fixture("Drafty", status, None, None);
            let id = newsletter.id().as_uuid().to_string();
            let service = StubNewsletterService::new(vec![newsletter]);

            let (code, body) = send_newsletters(&service, unpublish(&id)).await;

            assert_eq!(code, 409, "{status:?}: {body}");
            assert_eq!(body["data"]["message"], "the newsletter is not published");
        }
    }

    #[actix_web::test]
    async fn an_unknown_newsletter_is_404_and_a_refusal_403() {
        for (outcome, expected) in [
            (NewsletterOutcome::NotFound, 404),
            (NewsletterOutcome::Forbidden, 403),
        ] {
            let service = StubNewsletterService::admin(outcome.clone(), Vec::new());

            let (status, _) =
                send_newsletters(&service, unpublish(&uuid::Uuid::new_v4().to_string())).await;

            assert_eq!(status, expected, "{outcome:?}");
        }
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
                send_newsletters(&service, unpublish(&uuid::Uuid::new_v4().to_string())).await;

            assert_eq!(status, 403, "{outcome:?}");
            assert_eq!(body["data"]["message"], message, "{outcome:?}");
        }
    }

    #[actix_web::test]
    async fn a_malformed_id_is_404_and_unpublishes_nothing() {
        let service = StubNewsletterService::new(Vec::new());

        let (status, _) = send_newsletters(&service, unpublish("not-a-uuid")).await;

        assert_eq!(status, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Fails, Vec::new());

        let (status, body) =
            send_newsletters(&service, unpublish(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 500);
        assert!(!body.to_string().contains(STUB_CAUSE), "{body}");
    }
}
