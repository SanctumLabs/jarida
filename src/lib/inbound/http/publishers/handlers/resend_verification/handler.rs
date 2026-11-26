use crate::domain::access::ports::dto::publisher::ResendVerificationError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::resend_verification::resend_verification_request_dto::ResendVerificationRequestDto;
use crate::inbound::http::publishers::handlers::sign_up::handler::{
    check_ip_limit, check_your_email, shed,
};
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::publishers::sign_up_ip_limit::SignUpIpLimit;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::{HttpRequest, web};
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
///
/// Each detached resend holds a permit from [`PendingSignUps`], shared with sign-up. When none
/// is free the resend is dropped, logged without the address, and answered the same `202`.
///
/// Before anything else, the client IP is counted against [`SignUpIpLimit`], shared with
/// sign-up; over it the answer is `429` with `Retry-After`.
#[tracing::instrument(name = "Publisher resend verification request", skip_all)]
pub async fn resend_verification<P: PublisherServicePort>(
    http_request: HttpRequest,
    request: web::Json<ResendVerificationRequestDto>,
    publisher_service: web::Data<P>,
    pending_sign_ups: web::Data<PendingSignUps>,
    ip_limit: web::Data<SignUpIpLimit>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    check_ip_limit(&ip_limit, &http_request)?;
    let email = request.try_into_domain()?;
    let Some(permit) = pending_sign_ups.try_start() else {
        shed("resend_verification");
        return Ok(check_your_email());
    };
    actix_web::rt::spawn(
        async move {
            let _permit = permit;
            if let Err(ResendVerificationError::Unknown(e)) =
                publisher_service.resend_verification(&email).await
            {
                tracing::error!(error = ?e, "a verification resend failed");
            }
        }
        .instrument(tracing::Span::current()),
    );

    Ok(check_your_email())
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
    use crate::inbound::http::publishers::sign_up_ip_limit::SignUpIpLimit;
    use crate::inbound::http::test_support::{
        Answer, Outcome, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, send_publishers_capped, send_publishers_limited,
    };
    use actix_web::test::TestRequest;

    fn resend_request() -> TestRequest {
        TestRequest::post()
            .uri("/api/v1/publishers/resend-verification")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(r#"{"email": "someone@example.com"}"#)
    }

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
    async fn a_pending_sign_up_holds_the_permit_a_resend_needs() {
        // Sign-up and resend share one cap: with the only permit held by a sign-up, a resend
        // answers the same 202 and does no work, and runs again once the permit is released.
        let (service, gate) = StubPublisherService::gated(PublisherOutcome::Succeeds);
        let pending = PendingSignUps::new(std::num::NonZeroUsize::new(1).unwrap());
        let sign_up = TestRequest::post()
            .uri("/api/v1/publishers/sign-up")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(r#"{"email": "first@example.com", "display_name": "Ada"}"#);
        send_publishers_capped(&service, &pending, sign_up).await;

        let shed = send_publishers_capped(&service, &pending, resend_request()).await;
        let expected = resend(
            &StubPublisherService::new(PublisherOutcome::Succeeds),
            r#"{"email": "someone@example.com"}"#,
        )
        .await;

        assert_eq!(shed.status, 202);
        assert_eq!(shed.body, expected.body);
        gate.add_permits(1);
        service.finished(1).await;
        pending.wait_until_idle().await;
        assert_eq!(service.calls(), ["sign_up first@example.com Ada"]);

        let resumed = send_publishers_capped(&service, &pending, resend_request()).await;
        assert_eq!(resumed.status, 202);
        gate.add_permits(1);
        service.finished(1).await;
        assert_eq!(
            service.calls(),
            [
                "sign_up first@example.com Ada",
                "resend_verification someone@example.com"
            ]
        );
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

    /// Sign-up and resend share one per-IP limit, so a resend after a sign-up from the same
    /// client is refused before it reaches the service.
    #[actix_web::test]
    async fn a_resend_past_the_shared_ip_limit_gets_429_with_retry_after() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let pending = PendingSignUps::new(std::num::NonZeroUsize::new(4).unwrap());
        let limit = actix_web::web::Data::new(SignUpIpLimit::new(
            std::num::NonZeroU32::new(1).unwrap(),
            std::time::Duration::from_secs(60),
            std::num::NonZeroUsize::new(16).unwrap(),
            false,
        ));
        let peer = "192.0.2.1:1000".parse().unwrap();
        let sign_up = TestRequest::post()
            .uri("/api/v1/publishers/sign-up")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(r#"{"email": "new@example.com", "display_name": "Ada"}"#)
            .peer_addr(peer);

        let signed_up = send_publishers_limited(&service, &pending, &limit, sign_up).await;
        let resent =
            send_publishers_limited(&service, &pending, &limit, resend_request().peer_addr(peer))
                .await;
        pending.wait_until_idle().await;

        assert_eq!(signed_up.status, 202);
        assert_eq!(resent.status, 429);
        assert_eq!(resent.headers.get("Retry-After").unwrap(), "60");
        assert_eq!(service.calls().len(), 1, "{:?}", service.calls());
    }
}
