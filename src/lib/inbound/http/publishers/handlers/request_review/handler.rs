use crate::domain::access::ports::dto::publisher::RequestReviewError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::publishers::handlers::dto::profile_response_dto::ProfileResponseDto;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<RequestReviewError> for ApiError {
    fn from(e: RequestReviewError) -> Self {
        match e {
            RequestReviewError::Forbidden => Self::Forbidden(e.to_string()),
            RequestReviewError::WrongStatus => Self::Conflict(e.to_string()),
            RequestReviewError::Missing(_) => Self::BadRequest(e.to_string()),
            RequestReviewError::Unknown(cause) => cause.into(),
        }
    }
}

/// Sends the caller's Publisher Profile for an Admin to review, and returns it awaiting review.
#[tracing::instrument(name = "Request publisher review request", skip_all)]
pub async fn request_review<P: PublisherServicePort>(
    Caller(caller): Caller,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<ProfileResponseDto>, ApiError> {
    let profile = publisher_service.request_review(&caller).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        ProfileResponseDto::from(&profile),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::ReviewStatus;
    use crate::inbound::http::test_support::{
        Answer, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, signed_in,
    };
    use actix_web::test::TestRequest;

    async fn request(service: &StubPublisherService) -> Answer {
        let caller = StubAccessService::publisher(ReviewStatus::NotSubmitted);
        let request = signed_in(
            TestRequest::post().uri("/api/v1/publisher/profile/review"),
            None,
        );
        send_publishers(service, &caller, request).await
    }

    #[actix_web::test]
    async fn requesting_review_returns_the_profile_awaiting_review() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = request(&service).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(answer.body["data"]["review_status"], "awaiting_review");
        assert_eq!(service.calls(), ["request_review"]);
    }

    #[actix_web::test]
    async fn request_review_lists_missing_fields_as_400() {
        let service =
            StubPublisherService::new(PublisherOutcome::Missing(vec!["legal_name", "description"]));

        let answer = request(&service).await;

        assert_eq!(answer.status, 400);
        assert_eq!(
            answer.body["data"]["message"],
            "these fields are needed for review: legal_name, description"
        );
    }

    #[actix_web::test]
    async fn requesting_review_from_the_wrong_status_is_409() {
        let service = StubPublisherService::new(PublisherOutcome::WrongStatus);

        let answer = request(&service).await;

        assert_eq!(answer.status, 409);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = request(&service).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);

        let answer = request(&service).await;

        assert_eq!(answer.status, 403);
    }
}
