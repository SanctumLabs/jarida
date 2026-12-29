use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::access::values::ReasonError;
use crate::inbound::http::admin::handlers::caller::account_id;
use crate::inbound::http::admin::publishers::handlers::dto::publisher_response_dto::PublisherResponseDto;
use crate::inbound::http::admin::publishers::handlers::reject::reject_request_dto::RejectRequestDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Also the conversion for the reason of a suspension.
impl From<ReasonError> for ApiError {
    fn from(e: ReasonError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// Rejects a Profile awaiting review or re-review, with the reason the Publisher is told, if it
/// is still the version the Admin viewed.
#[tracing::instrument(name = "Reject publisher request", skip_all)]
pub async fn reject<P: PublisherServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    request: web::Json<RejectRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<PublisherResponseDto>, ApiError> {
    let id = account_id(&id)?;
    let reason = request.try_into_domain()?;
    let profile = publisher_service
        .reject(&caller, &id, &reason, request.expected_version)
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

    async fn send(service: &StubPublisherService, id: &str, body: Option<&str>) -> Answer {
        send_publishers(
            service,
            &StubAccessService::owner(Outcome::Succeeds),
            signed_in(
                TestRequest::post().uri(&format!("/api/v1/admin/publishers/{id}/reject")),
                body,
            ),
        )
        .await
    }

    #[actix_web::test]
    async fn reject_returns_the_profile_rejected() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();

        let answer = send(
            &service,
            &id.to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            answer.body["data"]["review_status"],
            ReviewStatus::Rejected.as_str()
        );
        assert_eq!(
            answer.body["data"]["id"],
            service.profile.account_id.as_uuid().to_string()
        );
        assert!(answer.body["data"].get("legal_name").is_none());
        assert_eq!(
            service.calls(),
            [format!("reject {id} Not enough detail 3")]
        );
    }

    #[actix_web::test]
    async fn reject_needs_a_reason() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();
        let too_long = format!(
            r#"{{"reason": "{}", "expected_version": 3}}"#,
            "x".repeat(1001)
        );

        for body in [
            Some(r#"{"expected_version": 3}"#),
            Some(r#"{"reason": "", "expected_version": 3}"#),
            Some(r#"{"reason": "   ", "expected_version": 3}"#),
            Some(r#"{"reason": null, "expected_version": 3}"#),
            Some(too_long.as_str()),
        ] {
            let answer = send(&service, &id.to_string(), body).await;
            assert_eq!(answer.status, 400, "{body:?}: {}", answer.body);
        }
        // A request with no body has no Content-Type, which actix-web answers with 415.
        let answer = send(&service, &id.to_string(), None).await;
        assert_eq!(answer.status, 415, "{}", answer.body);
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn a_reason_of_a_thousand_characters_is_passed_on_trimmed() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();
        let body = format!(
            r#"{{"reason": "  {}  ", "expected_version": 3}}"#,
            "x".repeat(1000)
        );

        let answer = send(&service, &id.to_string(), Some(&body)).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            service.calls(),
            [format!("reject {id} {} 3", "x".repeat(1000))]
        );
    }

    #[actix_web::test]
    async fn actions_from_the_wrong_status_are_409() {
        let service = StubPublisherService::new(PublisherOutcome::WrongStatus);

        let answer = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

        assert_eq!(answer.status, 409, "{}", answer.body);
    }

    #[actix_web::test]
    async fn an_unknown_publisher_or_a_malformed_id_is_404() {
        let service = StubPublisherService::new(PublisherOutcome::NotFound);

        let unknown = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;
        let malformed = send(
            &service,
            "not-a-uuid",
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

        assert_eq!(unknown.status, 404);
        assert_eq!(malformed.status, 404);
        assert_eq!(service.calls().len(), 1, "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn a_caller_the_service_refuses_is_403() {
        let service = StubPublisherService::new(PublisherOutcome::Forbidden);

        let answer = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

        assert_eq!(answer.status, 403);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }

    #[actix_web::test]
    async fn a_profile_changed_since_it_was_viewed_is_409_saying_so() {
        let service = StubPublisherService::new(PublisherOutcome::Changed);

        let answer = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail", "expected_version": 3}"#),
        )
        .await;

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
    async fn reject_needs_the_version_viewed() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4().to_string();

        for body in [
            Some(r#"{"reason": "Not enough detail"}"#),
            Some(r#"{"reason": "Not enough detail", "expected_version": null}"#),
            Some(r#"{"reason": "Not enough detail", "expected_version": -1}"#),
        ] {
            let answer = send(&service, &id, body).await;
            assert_eq!(answer.status, 400, "{body:?}: {}", answer.body);
        }
        assert!(service.calls().is_empty(), "{:?}", service.calls());
    }
}
