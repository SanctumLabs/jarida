use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::admin::handlers::caller::account_id;
use crate::inbound::http::admin::publishers::handlers::dto::publisher_response_dto::PublisherResponseDto;
use crate::inbound::http::admin::publishers::handlers::dto::reason_request_dto::ReasonRequestDto;
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Suspends a Verified, awaiting re-review or rejected Publisher, with the reason they are told.
/// Their Published Newsletters are unpublished.
#[tracing::instrument(name = "Suspend publisher request", skip_all)]
pub async fn suspend<P: PublisherServicePort>(
    Caller(caller): Caller,
    id: web::Path<String>,
    request: web::Json<ReasonRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<PublisherResponseDto>, ApiError> {
    let id = account_id(&id)?;
    let reason = request.try_into_domain()?;
    let profile = publisher_service.suspend(&caller, &id, &reason).await?;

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
                TestRequest::post().uri(&format!("/api/v1/admin/publishers/{id}/suspend")),
                body,
            ),
        )
        .await
    }

    #[actix_web::test]
    async fn suspend_returns_the_profile_suspended() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();

        let answer = send(
            &service,
            &id.to_string(),
            Some(r#"{"reason": "Not enough detail"}"#),
        )
        .await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            answer.body["data"]["review_status"],
            ReviewStatus::Suspended.as_str()
        );
        assert_eq!(
            answer.body["data"]["id"],
            service.profile.account_id.as_uuid().to_string()
        );
        assert!(answer.body["data"].get("legal_name").is_none());
        assert_eq!(service.calls(), [format!("suspend {id} Not enough detail")]);
    }

    #[actix_web::test]
    async fn suspend_needs_a_reason() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let id = uuid::Uuid::new_v4();
        let too_long = format!(r#"{{"reason": "{}"}}"#, "x".repeat(1001));

        for body in [
            Some("{}"),
            Some(r#"{"reason": ""}"#),
            Some(r#"{"reason": "   "}"#),
            Some(r#"{"reason": null}"#),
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
        let body = format!(r#"{{"reason": "  {}  "}}"#, "x".repeat(1000));

        let answer = send(&service, &id.to_string(), Some(&body)).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            service.calls(),
            [format!("suspend {id} {}", "x".repeat(1000))]
        );
    }

    #[actix_web::test]
    async fn actions_from_the_wrong_status_are_409() {
        let service = StubPublisherService::new(PublisherOutcome::WrongStatus);

        let answer = send(
            &service,
            &uuid::Uuid::new_v4().to_string(),
            Some(r#"{"reason": "Not enough detail"}"#),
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
            Some(r#"{"reason": "Not enough detail"}"#),
        )
        .await;
        let malformed = send(
            &service,
            "not-a-uuid",
            Some(r#"{"reason": "Not enough detail"}"#),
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
            Some(r#"{"reason": "Not enough detail"}"#),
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
            Some(r#"{"reason": "Not enough detail"}"#),
        )
        .await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
