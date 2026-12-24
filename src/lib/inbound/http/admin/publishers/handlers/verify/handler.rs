use crate::domain::access::ports::dto::publisher::ReviewError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::admin::handlers::caller::account_id;
use crate::inbound::http::admin::publishers::handlers::dto::publisher_response_dto::PublisherResponseDto;
use crate::inbound::http::admin::publishers::handlers::verify::verify_request_dto::VerifyRequestDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Also the conversion for rejecting, suspending and reinstating.
impl From<ReviewError> for ApiError {
    fn from(e: ReviewError) -> Self {
        match e {
            ReviewError::Forbidden => Self::Forbidden(e.to_string()),
            ReviewError::NotFound => Self::NotFound(e.to_string()),
            ReviewError::WrongStatus => Self::Conflict(e.to_string()),
            ReviewError::Changed => Self::Conflict(e.to_string()),
            ReviewError::Unknown(cause) => cause.into(),
        }
    }
}

/// Approves a Profile awaiting review or re-review, if it is still the version the Admin viewed.
#[tracing::instrument(name = "Verify publisher request", skip_all)]
pub async fn verify<P: PublisherServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    request: web::Json<VerifyRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<PublisherResponseDto>, ApiError> {
    let id = account_id(&id)?;
    let profile = publisher_service
        .verify(&caller, &id, request.expected_version)
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        PublisherResponseDto::from(&profile),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::access::values::ReviewStatus;
    use crate::inbound::http::test_support::{
        Answer, Outcome, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, signed_in,
    };
    use actix_web::test::TestRequest;

    /// The body naming the version the Admin viewed.
    const VIEWED: &str = r#"{"expected_version": 3}"#;

    async fn send(service: &StubPublisherService, id: &str, body: Option<&str>) -> Answer {
        send_publishers(
            service,
            &StubAccessService::owner(Outcome::Succeeds),
            signed_in(
                TestRequest::post().uri(&format!("/api/v1/admin/publishers/{id}/verify")),
                body,
            ),
        )
        .await
    }

    #[actix_web::test]
    async fn verify_returns_the_profile_verified() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();

        let answer = send(&service, &id.to_string(), Some(VIEWED)).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            answer.body["data"]["review_status"],
            ReviewStatus::Verified.as_str()
        );
        assert_eq!(
            answer.body["data"]["id"],
            service.profile.account_id.as_uuid().to_string()
        );
        assert!(answer.body["data"].get("legal_name").is_none());
        assert_eq!(service.calls(), [format!("verify {id} 3")]);
    }

    #[actix_web::test]
    async fn actions_from_the_wrong_status_are_409() {
        let service = StubPublisherService::new(PublisherOutcome::WrongStatus);

        let answer = send(&service, &uuid::Uuid::new_v4().to_string(), Some(VIEWED)).await;

        assert_eq!(answer.status, 409, "{}", answer.body);
    }

    #[actix_web::test]
    async fn an_unknown_publisher_or_a_malformed_id_is_404() {
        let service = StubPublisherService::new(PublisherOutcome::NotFound);

        let unknown = send(&service, &uuid::Uuid::new_v4().to_string(), Some(VIEWED)).await;
        let malformed = send(&service, "not-a-uuid", Some(VIEWED)).await;

        assert_eq!(unknown.status, 404);
        assert_eq!(malformed.status, 404);
        assert_eq!(service.calls().len(), 1, "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);

        let answer = send(&service, &uuid::Uuid::new_v4().to_string(), Some(VIEWED)).await;

        assert_eq!(answer.status, 403);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = send(&service, &uuid::Uuid::new_v4().to_string(), Some(VIEWED)).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }

    #[actix_web::test]
    async fn a_profile_changed_since_it_was_viewed_is_409_saying_so() {
        let service = StubPublisherService::new(PublisherOutcome::Changed);

        let answer = send(&service, &uuid::Uuid::new_v4().to_string(), Some(VIEWED)).await;

        assert_eq!(answer.status, 409, "{}", answer.body);
        assert!(
            answer
                .body
                .to_string()
                .contains("the publisher profile changed since you viewed it"),
            "{}",
            answer.body
        );
    }

    #[actix_web::test]
    async fn verify_needs_the_version_viewed() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4().to_string();

        for body in [
            Some("{}"),
            Some(r#"{"expected_version": null}"#),
            Some(r#"{"expected_version": -1}"#),
            Some(r#"{"expected_version": "3"}"#),
        ] {
            let answer = send(&service, &id, body).await;
            assert_eq!(answer.status, 400, "{body:?}: {}", answer.body);
        }
        // A request with no body has no Content-Type, which actix-web answers with 415.
        let answer = send(&service, &id, None).await;
        assert_eq!(answer.status, 415, "{}", answer.body);
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }
}
