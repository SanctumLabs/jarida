use crate::domain::access::ports::dto::publisher::SignUpError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::sign_up::sign_up_request_dto::{
    ParseSignUpHttpRequestError, SignUpRequestDto,
};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// Sign-up and resend answer with this whatever happened, so the answer cannot tell anyone
/// whether the address has an Account.
pub(crate) const CHECK_YOUR_EMAIL: &str =
    "if this address can be used, a verification link is on its way";

impl From<ParseSignUpHttpRequestError> for ApiError {
    fn from(e: ParseSignUpHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<SignUpError> for ApiError {
    fn from(e: SignUpError) -> Self {
        match e {
            SignUpError::Unknown(cause) => cause.into(),
        }
    }
}

/// Signs someone up as a Publisher, and answers `202 Accepted` with the same body whether the
/// address was new, belongs to an Unverified Publisher, belongs to any other Account, or is over
/// its verification request limit.
#[tracing::instrument(name = "Publisher sign-up request", skip_all)]
pub async fn sign_up<P: PublisherServicePort>(
    request: web::Json<SignUpRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    let sign_up = request.try_into_domain()?;
    publisher_service.sign_up(&sign_up).await?;

    Ok(ApiSuccess::new(
        StatusCode::ACCEPTED,
        MessageResponseDto::new(CHECK_YOUR_EMAIL),
    ))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{
        Answer, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers,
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
        assert_eq!(service.calls(), ["sign_up new@example.com Ada"]);
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = send(
            &service,
            r#"{"email": "new@example.com", "display_name": "Ada"}"#,
        )
        .await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
