use crate::domain::access::ports::dto::publisher::ProfileError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::publishers::handlers::dto::profile_response_dto::ProfileResponseDto;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Also the conversion for editing the Profile.
impl From<ProfileError> for ApiError {
    fn from(e: ProfileError) -> Self {
        match e {
            ProfileError::Forbidden => Self::Forbidden(e.to_string()),
            ProfileError::Conflict => Self::Conflict(e.to_string()),
            ProfileError::Unknown(cause) => cause.into(),
        }
    }
}

/// The caller's own Publisher Profile.
#[tracing::instrument(name = "Get publisher profile request", skip_all)]
pub async fn get_profile<P: PublisherServicePort>(
    Caller(caller): Caller,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<ProfileResponseDto>, ApiError> {
    let profile = publisher_service.get_profile(&caller).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        ProfileResponseDto::from(&profile),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::{LegalName, ReviewStatus};
    use crate::inbound::http::test_support::{
        PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService, send_publishers,
        signed_in,
    };
    use actix_web::test::TestRequest;

    fn get() -> TestRequest {
        signed_in(TestRequest::get().uri("/api/v1/publisher/profile"), None)
    }

    #[actix_web::test]
    async fn a_publisher_gets_their_profile() {
        let mut service = StubPublisherService::new(PublisherOutcome::Succeeds);
        service.profile.legal_name = Some(LegalName::new("Ada Lovelace").unwrap());
        let caller = StubAccessService::publisher(ReviewStatus::NotSubmitted);

        let answer = send_publishers(&service, &caller, get()).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        let data = &answer.body["data"];
        assert_eq!(data["display_name"], "Ada");
        assert_eq!(data["legal_name"], "Ada Lovelace");
        assert_eq!(data["organisation"], serde_json::Value::Null);
        assert_eq!(data["review_status"], "not_submitted");
        assert_eq!(service.calls(), ["get_profile"]);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);
        let caller = StubAccessService::publisher(ReviewStatus::NotSubmitted);

        let answer = send_publishers(&service, &caller, get()).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);
        let caller = StubAccessService::publisher(ReviewStatus::NotSubmitted);

        let answer = send_publishers(&service, &caller, get()).await;

        assert_eq!(answer.status, 403);
    }
}
