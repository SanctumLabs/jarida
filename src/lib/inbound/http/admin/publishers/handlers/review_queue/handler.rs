use crate::domain::access::ports::dto::publisher::ReviewQueueError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::admin::publishers::handlers::dto::publisher_response_dto::PublisherResponseDto;
use crate::inbound::http::admin::publishers::handlers::review_queue::review_queue_request_dto::{
    ParseReviewQueueHttpRequestError, ReviewQueueRequestDto,
};
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ReviewQueueError> for ApiError {
    fn from(e: ReviewQueueError) -> Self {
        match e {
            ReviewQueueError::Forbidden => Self::Forbidden(e.to_string()),
            ReviewQueueError::Unknown(cause) => cause.into(),
        }
    }
}

impl From<ParseReviewQueueHttpRequestError> for ApiError {
    fn from(e: ParseReviewQueueHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// The review queue: Publishers awaiting re-review, then awaiting review, each oldest request
/// first. With `?status=`, the Publishers in that Review Status instead.
#[tracing::instrument(name = "Review queue request", skip_all)]
pub async fn review_queue<P: PublisherServicePort>(
    Caller(caller): Caller,
    query: web::Query<ReviewQueueRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<Vec<PublisherResponseDto>>, ApiError> {
    let (status, page) = query.try_into_domain()?;
    let profiles = publisher_service
        .review_queue(&caller, status, page)
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        profiles.iter().map(PublisherResponseDto::from).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::entities::publisher_profile::PublisherProfile;
    use crate::domain::access::values::{DisplayName, LegalName, ReviewStatus};
    use crate::domain::shared::ids::AccountId;
    use crate::inbound::http::test_support::{
        Answer, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, signed_in,
    };
    use actix_web::test::TestRequest;

    async fn get(service: &StubPublisherService, query: &str) -> Answer {
        let caller =
            StubAccessService::owner(crate::inbound::http::test_support::Outcome::Succeeds);
        send_publishers(
            service,
            &caller,
            signed_in(
                TestRequest::get().uri(&format!("/api/v1/admin/publishers{query}")),
                None,
            ),
        )
        .await
    }

    fn profile_in(name: &str, status: ReviewStatus) -> PublisherProfile {
        let mut profile = PublisherProfile::new(AccountId::new(), DisplayName::new(name).unwrap());
        profile.legal_name = Some(LegalName::new("Secret Legal Name").unwrap());
        profile.review_status = status;
        profile.review_requested_at = Some(chrono::Utc::now());
        profile
    }

    #[actix_web::test]
    async fn the_queue_returns_re_reviews_first() {
        let mut service = StubPublisherService::new(PublisherOutcome::Succeeds);
        service.queue = vec![
            profile_in("Again", ReviewStatus::AwaitingReReview),
            profile_in("First", ReviewStatus::AwaitingReview),
        ];

        let answer = get(&service, "").await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        let listed = answer.body["data"].as_array().unwrap();
        assert_eq!(listed[0]["display_name"], "Again");
        assert_eq!(listed[0]["review_status"], "awaiting_re_review");
        assert_eq!(listed[1]["review_status"], "awaiting_review");
        assert_eq!(
            listed[0]["id"],
            service.queue[0].account_id.as_uuid().to_string()
        );
        assert!(listed[0]["review_requested_at"].is_string());
        // Only the detail route shows the legal name.
        assert!(!answer.body.to_string().contains("Secret Legal Name"));
        assert_eq!(service.calls(), ["review_queue None 1 20"]);
    }

    #[actix_web::test]
    async fn a_status_and_a_page_are_passed_on() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = get(&service, "?status=suspended&page=2&per_page=5").await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(service.calls(), [r#"review_queue Some("suspended") 2 5"#]);
    }

    #[actix_web::test]
    async fn an_unknown_status_or_page_out_of_range_is_400() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        for query in [
            "?status=pending",
            "?status=",
            "?status=Verified",
            "?page=0",
            "?per_page=0",
            "?per_page=101",
            "?page=x",
        ] {
            let answer = get(&service, query).await;
            assert_eq!(answer.status, 400, "{query}: {}", answer.body);
        }
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);

        assert_eq!(get(&service, "").await.status, 403);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = get(&service, "").await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
