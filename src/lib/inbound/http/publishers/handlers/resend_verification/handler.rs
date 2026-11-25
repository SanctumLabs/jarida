use crate::domain::access::ports::dto::publisher::ResendVerificationError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::resend_verification::resend_verification_request_dto::ResendVerificationRequestDto;
use crate::inbound::http::publishers::handlers::sign_up::handler::CHECK_YOUR_EMAIL;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ResendVerificationError> for ApiError {
    fn from(e: ResendVerificationError) -> Self {
        match e {
            ResendVerificationError::Unknown(cause) => cause.into(),
        }
    }
}

/// Sends an Unverified Publisher a fresh verification link, and answers `202 Accepted` with the
/// same body as a sign-up, whatever the address is. A malformed address is `400`. The
/// `EmailAddressError` conversion is next to the invite handler.
#[tracing::instrument(name = "Publisher resend verification request", skip_all)]
pub async fn resend_verification<P: PublisherServicePort>(
    request: web::Json<ResendVerificationRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    let email = request.try_into_domain()?;
    publisher_service.resend_verification(&email).await?;

    Ok(ApiSuccess::new(
        StatusCode::ACCEPTED,
        MessageResponseDto::new(CHECK_YOUR_EMAIL),
    ))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{
        Answer, Outcome, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers,
    };
    use actix_web::test::TestRequest;

    async fn resend(service: &StubPublisherService, body: &str) -> Answer {
        let request = TestRequest::post()
            .uri("/api/v1/publishers/resend-verification")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body.to_string());
        send_publishers(
            service,
            &StubAccessService::owner(Outcome::Succeeds),
            request,
        )
        .await
    }

    #[actix_web::test]
    async fn resending_is_202_with_the_sign_up_answer() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = resend(&service, r#"{"email": "someone@example.com"}"#).await;

        assert_eq!(answer.status, 202);
        assert_eq!(
            answer.body["data"]["message"],
            "if this address can be used, a verification link is on its way"
        );
        assert_eq!(service.calls(), ["resend_verification someone@example.com"]);
    }

    #[actix_web::test]
    async fn a_malformed_email_is_400_and_sends_nothing() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = resend(&service, r#"{"email": "nope"}"#).await;

        assert_eq!(answer.status, 400);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = resend(&service, r#"{"email": "someone@example.com"}"#).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
