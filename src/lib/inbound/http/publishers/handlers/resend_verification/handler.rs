use crate::domain::access::ports::dto::publisher::ResendVerificationError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::resend_verification::resend_verification_request_dto::ResendVerificationRequestDto;
use crate::inbound::http::publishers::handlers::sign_up::handler::CHECK_YOUR_EMAIL;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use tracing::Instrument;

/// Sends an Unverified Publisher a fresh verification link, and answers `202 Accepted` with the
/// same body as a sign-up, whatever the address is. A malformed address is `400`. The
/// `EmailAddressError` conversion is next to the invite handler.
///
/// The resend runs detached from the request, and the `202` is sent without waiting for it: only
/// an Unverified Publisher's address replaces its token in a transaction, so a response that
/// waited would take longer for those addresses than for the rest and tell a caller who times it
/// which they are. A failure therefore never reaches the caller: it is logged, without the
/// address. The domain has no runtime to spawn on, so this lives here.
#[tracing::instrument(name = "Publisher resend verification request", skip_all)]
pub async fn resend_verification<P: PublisherServicePort>(
    request: web::Json<ResendVerificationRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    let email = request.try_into_domain()?;
    actix_web::rt::spawn(
        async move {
            if let Err(ResendVerificationError::Unknown(e)) =
                publisher_service.resend_verification(&email).await
            {
                tracing::error!(error = ?e, "a verification resend failed");
            }
        }
        .instrument(tracing::Span::current()),
    );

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
        service.finished(1).await;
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
    async fn a_failure_still_answers_the_same_202() {
        // The failure is logged by the detached call; the caller learns nothing from it.
        let failing = StubPublisherService::new(PublisherOutcome::Fails);
        let succeeding = StubPublisherService::new(PublisherOutcome::Succeeds);
        let body = r#"{"email": "someone@example.com"}"#;

        let failed = resend(&failing, body).await;
        let succeeded = resend(&succeeding, body).await;

        assert_eq!(failed.status, 202);
        assert_eq!(failed.body, succeeded.body);
        assert!(!failed.body.to_string().contains(STUB_CAUSE));
        failing.finished(1).await;
        succeeding.finished(1).await;
    }

    #[actix_web::test]
    async fn the_202_answers_before_the_resend_finishes() {
        let (service, gate) = StubPublisherService::gated(PublisherOutcome::Succeeds);

        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            resend(&service, r#"{"email": "someone@example.com"}"#),
        )
        .await
        .expect("the response waited for the resend");

        assert_eq!(answer.status, 202);
        assert_eq!(service.done.available_permits(), 0, "the resend finished");
        gate.add_permits(1);
        service.finished(1).await;
        assert_eq!(service.calls(), ["resend_verification someone@example.com"]);
    }
}
