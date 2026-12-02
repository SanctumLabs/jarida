use crate::domain::access::ports::dto::publisher::SignUpError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::sign_up::sign_up_request_dto::{
    ParseSignUpHttpRequestError, SignUpRequestDto,
};
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use tracing::Instrument;

/// Sign-up and resend answer with this whatever happened, so the answer cannot tell anyone
/// whether the address has an Account.
pub(crate) const CHECK_YOUR_EMAIL: &str =
    "if this address can be used, a verification link is on its way";

impl From<ParseSignUpHttpRequestError> for ApiError {
    fn from(e: ParseSignUpHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// Signs someone up as a Publisher, and answers `202 Accepted` with the same body whether the
/// address was new, belongs to an Unverified Publisher, belongs to any other Account, or is over
/// its verification request limit.
///
/// The sign-up runs detached from the request, and the `202` is sent without waiting for it.
/// Each case does different work after the address is looked up (a new address inserts an
/// Account in a transaction, an Unverified one replaces its token, any other only records its
/// already-registered email), so a response that waited would take longer or shorter by case
/// and tell a caller who times it whether the address has an Account. A failure therefore never
/// reaches the caller: it is logged, without the address. The domain has no runtime to spawn on,
/// so this lives here.
///
/// Each detached sign-up holds a permit from [`PendingSignUps`], shared with resend. When none
/// is free the sign-up is dropped, logged without the address, and answered the same `202`.
///
/// The route is wrapped in [`limit_per_ip`], shared with resend, so a client over the per-IP
/// limit is answered `429` before this runs or its body is read. That tells nothing about any
/// Account, so it does not break the rule above.
///
/// [`limit_per_ip`]: crate::inbound::http::publishers::sign_up_ip_limit::limit_per_ip
#[tracing::instrument(name = "Publisher sign-up request", skip_all)]
pub async fn sign_up<P: PublisherServicePort>(
    request: web::Json<SignUpRequestDto>,
    publisher_service: web::Data<P>,
    pending_sign_ups: web::Data<PendingSignUps>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    let sign_up = request.try_into_domain()?;
    let Some(permit) = pending_sign_ups.try_start() else {
        shed("sign_up");
        return Ok(check_your_email());
    };
    actix_web::rt::spawn(
        async move {
            let _permit = permit;
            if let Err(SignUpError::Unknown(e)) = publisher_service.sign_up(&sign_up).await {
                tracing::error!(error = ?e, "a publisher sign-up failed");
            }
        }
        .instrument(tracing::Span::current()),
    );

    Ok(check_your_email())
}

/// The `202` sign-up and resend answer with, whatever happened.
pub(crate) fn check_your_email() -> ApiSuccess<MessageResponseDto> {
    ApiSuccess::new(
        StatusCode::ACCEPTED,
        MessageResponseDto::new(CHECK_YOUR_EMAIL),
    )
}

/// Logs a sign-up or resend dropped because [`PendingSignUps`] had no permit free, without the
/// address. `monotonic_counter.*` follows the tracing-opentelemetry naming, so the count can
/// become a metric.
pub(crate) fn shed(operation: &'static str) {
    tracing::warn!(
        monotonic_counter.publisher_verification_requests_shed = 1_u64,
        operation,
        "too many sign-ups and resends are pending, so this one was dropped"
    );
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
    use crate::inbound::http::publishers::sign_up_ip_limit::{ClientIpSource, SignUpIpLimit};
    use crate::inbound::http::test_support::{
        Answer, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers, send_publishers_capped, send_publishers_limited,
    };
    use actix_web::http::header::DATE;
    use actix_web::test::TestRequest;

    fn sign_up(body: &str) -> TestRequest {
        TestRequest::post()
            .uri("/api/v1/publishers/sign-up")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body.to_string())
    }

    async fn send(service: &StubPublisherService, body: &str) -> Answer {
        send_publishers(
            service,
            &StubAccessService::owner(crate::inbound::http::test_support::Outcome::Succeeds),
            sign_up(body),
        )
        .await
    }

    /// Every header but `date`, which differs by the second.
    fn headers(answer: &Answer) -> Vec<(String, String)> {
        let mut headers: Vec<_> = answer
            .headers
            .iter()
            .filter(|(name, _)| *name != DATE)
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_string()))
            .collect();
        headers.sort();
        headers
    }

    #[actix_web::test]
    async fn sign_up_responses_are_identical() {
        // The real service answers `Ok` for a new address and for one that has an Account; the
        // handler must turn both into the same response.
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let new = send(
            &service,
            r#"{"email": "new@example.com", "display_name": "Ada"}"#,
        )
        .await;
        let existing = send(
            &service,
            r#"{"email": "owner@example.com", "display_name": "Ada"}"#,
        )
        .await;

        assert_eq!(new.status, 202);
        assert_eq!(new.status, existing.status);
        assert_eq!(headers(&new), headers(&existing));
        assert_eq!(new.body, existing.body);
        assert_eq!(
            new.body["data"]["message"],
            "if this address can be used, a verification link is on its way"
        );
        service.finished(2).await;
        assert_eq!(
            service.calls(),
            [
                "sign_up new@example.com Ada",
                "sign_up owner@example.com Ada"
            ]
        );
    }

    #[actix_web::test]
    async fn a_malformed_email_or_display_name_is_400_and_signs_up_nobody() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        for body in [
            r#"{"email": "not-an-email", "display_name": "Ada"}"#,
            r#"{"email": "new@example.com", "display_name": ""}"#,
            r#"{"email": "new@example.com"}"#,
        ] {
            let answer = send(&service, body).await;
            assert_eq!(answer.status, 400, "{body}: {}", answer.body);
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_password_at_sign_up_is_not_taken() {
        // Sign-up has no password; a client that sends one gets it ignored, not stored.
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = send(
            &service,
            r#"{"email": "new@example.com", "display_name": "Ada", "password": "a long enough password"}"#,
        )
        .await;

        assert_eq!(answer.status, 202);
        service.finished(1).await;
        assert_eq!(service.calls(), ["sign_up new@example.com Ada"]);
    }

    #[actix_web::test]
    async fn a_failure_still_answers_the_same_202() {
        // The failure is logged by the detached call; the caller learns nothing from it.
        let failing = StubPublisherService::new(PublisherOutcome::Fails);
        let succeeding = StubPublisherService::new(PublisherOutcome::Succeeds);
        let body = r#"{"email": "new@example.com", "display_name": "Ada"}"#;

        let failed = send(&failing, body).await;
        let succeeded = send(&succeeding, body).await;

        assert_eq!(failed.status, 202);
        assert_eq!(failed.body, succeeded.body);
        assert_eq!(headers(&failed), headers(&succeeded));
        assert!(!failed.body.to_string().contains(STUB_CAUSE));
        failing.finished(1).await;
        succeeding.finished(1).await;
    }

    fn one_pending() -> PendingSignUps {
        PendingSignUps::new(std::num::NonZeroUsize::new(1).unwrap())
    }

    #[actix_web::test]
    async fn at_capacity_a_sign_up_answers_the_same_202_and_does_no_work() {
        // The gated stub holds the only permit until the test opens the gate.
        let (service, gate) = StubPublisherService::gated(PublisherOutcome::Succeeds);
        let pending = one_pending();

        let held = send_publishers_capped(
            &service,
            &pending,
            sign_up(r#"{"email": "first@example.com", "display_name": "Ada"}"#),
        )
        .await;
        let shed = send_publishers_capped(
            &service,
            &pending,
            sign_up(r#"{"email": "second@example.com", "display_name": "Ada"}"#),
        )
        .await;

        assert_eq!(shed.status, 202);
        assert_eq!(shed.status, held.status);
        assert_eq!(headers(&shed), headers(&held));
        assert_eq!(shed.body, held.body);
        gate.add_permits(1);
        service.finished(1).await;
        pending.wait_until_idle().await;
        assert_eq!(service.calls(), ["sign_up first@example.com Ada"]);
    }

    #[actix_web::test]
    async fn once_a_permit_is_released_sign_ups_run_again() {
        let (service, gate) = StubPublisherService::gated(PublisherOutcome::Succeeds);
        let pending = one_pending();
        send_publishers_capped(
            &service,
            &pending,
            sign_up(r#"{"email": "first@example.com", "display_name": "Ada"}"#),
        )
        .await;
        gate.add_permits(1);
        service.finished(1).await;
        pending.wait_until_idle().await;

        let answer = send_publishers_capped(
            &service,
            &pending,
            sign_up(r#"{"email": "second@example.com", "display_name": "Ada"}"#),
        )
        .await;

        assert_eq!(answer.status, 202);
        gate.add_permits(1);
        service.finished(1).await;
        assert_eq!(
            service.calls(),
            [
                "sign_up first@example.com Ada",
                "sign_up second@example.com Ada"
            ]
        );
    }

    #[actix_web::test]
    async fn the_202_answers_before_the_sign_up_finishes() {
        let (service, gate) = StubPublisherService::gated(PublisherOutcome::Succeeds);

        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            send(
                &service,
                r#"{"email": "new@example.com", "display_name": "Ada"}"#,
            ),
        )
        .await
        .expect("the response waited for the sign-up");

        assert_eq!(answer.status, 202);
        assert_eq!(service.done.available_permits(), 0, "the sign-up finished");
        gate.add_permits(1);
        service.finished(1).await;
        assert_eq!(service.calls(), ["sign_up new@example.com Ada"]);
    }

    /// One sign-up or resend per client a minute, with the client IP read from `source`.
    fn one_per_ip(source: ClientIpSource) -> actix_web::web::Data<SignUpIpLimit> {
        actix_web::web::Data::new(SignUpIpLimit::new(
            std::num::NonZeroU32::new(1).unwrap(),
            std::time::Duration::from_secs(60),
            std::num::NonZeroUsize::new(16).unwrap(),
            source,
        ))
    }

    const BODY: &str = r#"{"email": "new@example.com", "display_name": "Ada"}"#;

    fn sign_up_from(peer: &str) -> TestRequest {
        sign_up(BODY).peer_addr(peer.parse().unwrap())
    }

    #[actix_web::test]
    async fn a_client_over_its_ip_limit_gets_429_with_retry_after_and_no_sign_up() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let pending = PendingSignUps::new(std::num::NonZeroUsize::new(4).unwrap());
        let limit = one_per_ip(ClientIpSource::Peer);

        let first =
            send_publishers_limited(&service, &pending, &limit, sign_up_from("192.0.2.1:1000"))
                .await;
        let second =
            send_publishers_limited(&service, &pending, &limit, sign_up_from("192.0.2.1:2000"))
                .await;
        let other =
            send_publishers_limited(&service, &pending, &limit, sign_up_from("192.0.2.2:1000"))
                .await;
        pending.wait_until_idle().await;

        assert_eq!(first.status, 202);
        assert_eq!(second.status, 429);
        assert_eq!(second.headers.get("Retry-After").unwrap(), "60");
        assert_eq!(
            second.body["data"]["message"],
            "too many sign-up requests from your network; try again later"
        );
        assert_eq!(other.status, 202);
        // The refused request reached no service.
        assert_eq!(service.calls().len(), 2, "{:?}", service.calls());
    }

    #[actix_web::test]
    async fn behind_a_trusted_proxy_the_forwarded_client_is_limited() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let pending = PendingSignUps::new(std::num::NonZeroUsize::new(4).unwrap());
        let limit = one_per_ip(ClientIpSource::XForwardedFor {
            hops: std::num::NonZeroUsize::new(1).unwrap(),
        });
        // Every request comes through the proxy; the client sets the left-most hop itself.
        let via_proxy = |forwarded_for: &str| {
            sign_up_from("10.0.0.1:443")
                .insert_header(("X-Forwarded-For", forwarded_for.to_string()))
        };

        let first =
            send_publishers_limited(&service, &pending, &limit, via_proxy("198.51.100.1")).await;
        let spoofed = send_publishers_limited(
            &service,
            &pending,
            &limit,
            via_proxy("203.0.113.77, 198.51.100.1"),
        )
        .await;
        let other =
            send_publishers_limited(&service, &pending, &limit, via_proxy("198.51.100.2")).await;
        pending.wait_until_idle().await;

        assert_eq!(first.status, 202);
        assert_eq!(spoofed.status, 429);
        assert_eq!(other.status, 202);
    }

    /// The limit runs before the body is read, so a client over it is answered `429` whatever
    /// it sent, and spends no parsing.
    #[actix_web::test]
    async fn a_client_over_its_ip_limit_gets_429_even_for_a_malformed_body() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);
        let pending = PendingSignUps::new(std::num::NonZeroUsize::new(4).unwrap());
        let limit = one_per_ip(ClientIpSource::Peer);
        let peer = "192.0.2.1:1000".parse().unwrap();

        let first = send_publishers_limited(
            &service,
            &pending,
            &limit,
            sign_up("not json").peer_addr(peer),
        )
        .await;
        let second = send_publishers_limited(
            &service,
            &pending,
            &limit,
            sign_up("not json").peer_addr(peer),
        )
        .await;

        assert_eq!(first.status, 400);
        assert_eq!(second.status, 429);
        assert_eq!(second.headers.get("Retry-After").unwrap(), "60");
        assert!(service.calls().is_empty());
    }
}
