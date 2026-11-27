use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::publishers::handlers::dto::profile_response_dto::ProfileResponseDto;
use crate::inbound::http::publishers::handlers::update_profile::update_profile_request_dto::{
    ParseUpdateProfileHttpRequestError, UpdateProfileRequestDto,
};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseUpdateProfileHttpRequestError> for ApiError {
    fn from(e: ParseUpdateProfileHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// Edits the caller's own Publisher Profile and returns it as stored. A legal name or
/// organisation change on a Verified Profile sends it back for review. The `ProfileError`
/// conversion is next to the get handler.
#[tracing::instrument(name = "Update publisher profile request", skip_all)]
pub async fn update_profile<P: PublisherServicePort>(
    Caller(caller): Caller,
    request: web::Json<UpdateProfileRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<ProfileResponseDto>, ApiError> {
    let changes = request.try_into_domain()?;
    let profile = publisher_service.update_profile(&caller, changes).await?;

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

    async fn patch(service: &StubPublisherService, body: &str) -> Answer {
        let caller = StubAccessService::publisher(ReviewStatus::NotSubmitted);
        let request = signed_in(
            TestRequest::patch().uri("/api/v1/publisher/profile"),
            Some(body),
        );
        send_publishers(service, &caller, request).await
    }

    #[actix_web::test]
    async fn an_edit_returns_the_profile_as_stored() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = patch(
            &service,
            r#"{"legal_name": "Ada Lovelace", "website": "https://ada.example.com"}"#,
        )
        .await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(answer.body["data"]["legal_name"], "Ada Lovelace");
        assert_eq!(answer.body["data"]["website"], "https://ada.example.com");
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn a_malformed_field_is_400_and_edits_nothing() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        for body in [
            r#"{"country": "gb"}"#,
            r#"{"legal_name": null}"#,
            r#"{"display_name": ""}"#,
        ] {
            let answer = patch(&service, body).await;
            assert_eq!(answer.status, 400, "{body}: {}", answer.body);
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_profile_that_kept_changing_is_409() {
        let service = StubPublisherService::new(PublisherOutcome::Conflict);

        let answer = patch(&service, r#"{"legal_name": "Ada Lovelace"}"#).await;

        assert_eq!(answer.status, 409);
        assert_eq!(
            answer.body["data"]["message"],
            "the publisher profile kept changing; try again"
        );
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = patch(&service, r#"{"legal_name": "Ada Lovelace"}"#).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
