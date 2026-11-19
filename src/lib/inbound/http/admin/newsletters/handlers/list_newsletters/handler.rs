use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::newsletter::ListNewslettersError;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::newsletters::handlers::dto::admin_newsletter_dto::AdminNewsletterResponseDto;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<ListNewslettersError> for ApiError {
    fn from(e: ListNewslettersError) -> Self {
        match e {
            ListNewslettersError::Forbidden => Self::Forbidden(e.to_string()),
            ListNewslettersError::Unknown(cause) => cause.into(),
        }
    }
}

/// Every Newsletter that is not purged, in any status, for an Admin. A Deleted one whose Restore
/// Window has passed is listed until it is purged, marked `permanently_deleted`.
#[tracing::instrument(name = "Admin list newsletters request", skip_all)]
pub async fn list_newsletters<A: AuthenticationServicePort, N: NewsletterServicePort>(
    token: BearerToken,
    access_service: web::Data<A>,
    newsletter_service: web::Data<N>,
) -> Result<ApiSuccess<Vec<AdminNewsletterResponseDto>>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let newsletters = newsletter_service.list_for_admins(&caller).await?;
    let now = Utc::now();

    Ok(ApiSuccess::new(
        StatusCode::OK,
        newsletters
            .iter()
            .map(|n| AdminNewsletterResponseDto::new(n, newsletter_service.as_ref(), now))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::values::newsletter_status::NewsletterStatus;
    use crate::inbound::http::test_support::{
        NewsletterOutcome, STUB_CAUSE, StubNewsletterService, deleted_fixture, newsletter_fixture,
        send_newsletters, signed_in,
    };
    use actix_web::test::TestRequest;

    fn list() -> TestRequest {
        signed_in(TestRequest::get().uri("/api/v1/admin/newsletters"), None)
    }

    #[actix_web::test]
    async fn every_status_is_listed_with_its_own() {
        let service = StubNewsletterService::new(vec![
            newsletter_fixture("Drafty", NewsletterStatus::Draft, None, None),
            newsletter_fixture("Live", NewsletterStatus::Published, Some("k/icon"), None),
            deleted_fixture("Gone", 2),
        ]);

        let (status, body) = send_newsletters(&service, list()).await;

        assert_eq!(status, 200);
        let statuses: Vec<_> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["status"].as_str().unwrap())
            .collect();
        assert_eq!(statuses, ["draft", "published", "deleted"]);
        assert_eq!(
            body["data"][1]["icon_url"],
            format!("{}/k/icon", StubNewsletterService::CDN)
        );
        assert!(body["data"][1]["published_at"].is_string());
        assert!(body["data"][2]["deleted_at"].is_string());
        assert!(body["data"][2]["restorable_until"].is_string());
    }

    #[actix_web::test]
    async fn a_listed_deleted_newsletter_past_its_window_is_marked_permanently_deleted() {
        let service = StubNewsletterService::new(vec![
            deleted_fixture("Old", 45),
            deleted_fixture("Recent", 3),
        ]);

        let (_, body) = send_newsletters(&service, list()).await;

        assert_eq!(body["data"][0]["status"], "deleted");
        assert_eq!(body["data"][0]["permanently_deleted"], true);
        assert_eq!(body["data"][1]["status"], "deleted");
        assert_eq!(body["data"][1]["permanently_deleted"], false);
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Forbidden, Vec::new());

        let (status, _) = send_newsletters(&service, list()).await;

        assert_eq!(status, 403);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubNewsletterService::admin(NewsletterOutcome::Fails, Vec::new());

        let (status, body) = send_newsletters(&service, list()).await;

        assert_eq!(status, 500);
        assert!(!body.to_string().contains(STUB_CAUSE), "{body}");
    }
}
