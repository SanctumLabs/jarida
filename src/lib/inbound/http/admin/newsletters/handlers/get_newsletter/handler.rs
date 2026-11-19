use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::GetNewsletterError;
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

impl From<GetNewsletterError> for ApiError {
    fn from(e: GetNewsletterError) -> Self {
        match e {
            GetNewsletterError::Forbidden => Self::Forbidden(e.to_string()),
            GetNewsletterError::NotFound => Self::NotFound(e.to_string()),
            GetNewsletterError::Unknown(cause) => cause.into(),
        }
    }
}

/// A Newsletter in any status, for an Admin. A Deleted one whose Restore Window has passed is
/// still returned until it is purged, marked `permanently_deleted`.
#[tracing::instrument(name = "Admin get newsletter request", skip_all)]
pub async fn get_newsletter<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<AdminNewsletterResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let id = newsletter_id(&id)?;
    let newsletter = newsletter_service.get_for_admins(&caller, &id).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        AdminNewsletterResponseDto::new(&newsletter, newsletter_service.as_ref(), Utc::now()),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, StubNewsletterService, deleted_fixture, newsletter_fixture,
        send_newsletters, signed_in,
    };
    use actix_web::test::TestRequest;
    use serde_json::json;

    fn get(id: &str) -> TestRequest {
        signed_in(
            TestRequest::get().uri(&format!("/api/v1/admin/newsletters/{id}")),
            None,
        )
    }

    #[actix_web::test]
    async fn a_draft_is_returned_with_its_status() {
        let draft = newsletter_fixture("Drafty", NewsletterStatus::Draft, None, None);
        let id = draft.id().as_uuid();
        let service = StubNewsletterService::new(vec![draft]);

        let (status, body) = send_newsletters(&service, get(&id.to_string())).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["id"], id.to_string());
        assert_eq!(body["data"]["status"], "draft");
        assert_eq!(body["data"]["published_at"], json!(null));
        assert_eq!(body["data"]["deleted_at"], json!(null));
        assert_eq!(body["data"]["permanently_deleted"], false);
    }

    #[actix_web::test]
    async fn a_deleted_newsletter_past_its_window_says_it_is_permanently_deleted() {
        let gone = deleted_fixture("Long gone", 31);
        let id = gone.id().as_uuid();
        let service = StubNewsletterService::new(vec![gone]);

        let (status, body) = send_newsletters(&service, get(&id.to_string())).await;

        assert_eq!(status, 200);
        assert_eq!(body["data"]["status"], "deleted");
        assert_eq!(body["data"]["permanently_deleted"], true);
        let until: chrono::DateTime<chrono::Utc> = body["data"]["restorable_until"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(until < chrono::Utc::now(), "{until}");
    }

    #[actix_web::test]
    async fn a_deleted_newsletter_within_its_window_is_restorable() {
        let recent = deleted_fixture("Just gone", 1);
        let id = recent.id().as_uuid();
        let service = StubNewsletterService::new(vec![recent]);

        let (_, body) = send_newsletters(&service, get(&id.to_string())).await;

        assert_eq!(body["data"]["status"], "deleted");
        assert_eq!(body["data"]["permanently_deleted"], false);
        assert!(body["data"]["deleted_by"].is_string(), "{body}");
        let until: chrono::DateTime<chrono::Utc> = body["data"]["restorable_until"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(until > chrono::Utc::now(), "{until}");
    }

    #[actix_web::test]
    async fn an_unknown_or_malformed_id_is_404() {
        let service = StubNewsletterService::new(Vec::new());

        for id in [uuid::Uuid::new_v4().to_string(), "not-a-uuid".to_string()] {
            let (status, _) = send_newsletters(&service, get(&id)).await;
            assert_eq!(status, 404, "{id}");
        }
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) = send_newsletters(&service, get(&uuid::Uuid::new_v4().to_string())).await;

        assert_eq!(status, 403);
    }
}
