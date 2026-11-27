use crate::domain::access::ports::dto::publisher::VerifyEmailError;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::inbound::http::publishers::handlers::dto::message_response_dto::MessageResponseDto;
use crate::inbound::http::publishers::handlers::verify_email::verify_email_request_dto::{
    ParseVerifyEmailHttpRequestError, VerifyEmailRequestDto,
};
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

const UNKNOWN_TOKEN: &str = "unknown verification token";

impl From<ParseVerifyEmailHttpRequestError> for ApiError {
    fn from(e: ParseVerifyEmailHttpRequestError) -> Self {
        match e {
            ParseVerifyEmailHttpRequestError::Token(_) => Self::NotFound(UNKNOWN_TOKEN.to_string()),
            ParseVerifyEmailHttpRequestError::Password(_) => Self::BadRequest(e.to_string()),
        }
    }
}

impl From<VerifyEmailError> for ApiError {
    fn from(e: VerifyEmailError) -> Self {
        match e {
            VerifyEmailError::UnknownToken => Self::NotFound(UNKNOWN_TOKEN.to_string()),
            VerifyEmailError::Expired => Self::Gone(e.to_string()),
            VerifyEmailError::Unknown(cause) => cause.into(),
        }
    }
}

/// Verifies a Publisher's Email Address with the token from their email and sets the password
/// they chose, making their Account Active. A password that breaks the rules is `400` and never
/// reaches the service, so the token stays usable.
#[tracing::instrument(name = "Publisher verify email request", skip_all)]
pub async fn verify_email<P: PublisherServicePort>(
    request: web::Json<VerifyEmailRequestDto>,
    publisher_service: web::Data<P>,
) -> Result<ApiSuccess<MessageResponseDto>, ApiError> {
    let (token, password) = request.try_into_domain()?;
    publisher_service.verify_email(&token, &password).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        MessageResponseDto::new("your email address is verified; you can log in"),
    ))
}

#[cfg(test)]
mod tests {
    use crate::inbound::http::test_support::{
        Answer, Outcome, PublisherOutcome, STUB_CAUSE, StubAccessService, StubPublisherService,
        send_publishers,
    };
    use actix_web::test::TestRequest;

    const GOOD_PASSWORD: &str = "a long enough password";

    fn token() -> String {
        "ab".repeat(32)
    }

    async fn verify(service: &StubPublisherService, token: &str, password: &str) -> Answer {
        let request = TestRequest::post()
            .uri("/api/v1/publishers/verify-email")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(format!(
                r#"{{"token": "{token}", "password": "{password}"}}"#
            ));
        send_publishers(
            service,
            &StubAccessService::owner(Outcome::Succeeds),
            request,
        )
        .await
    }

    #[actix_web::test]
    async fn verifying_is_200() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = verify(&service, &token(), GOOD_PASSWORD).await;

        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(service.calls(), [format!("verify_email {}", token())]);
    }

    #[actix_web::test]
    async fn a_weak_password_at_verify_email_is_400() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        for (password, reason) in [
            ("short", "password must be at least 12 characters"),
            (&"x".repeat(129), "password must be at most 128 characters"),
        ] {
            let answer = verify(&service, &token(), password).await;

            assert_eq!(answer.status, 400);
            assert_eq!(answer.body["data"]["message"], reason);
        }
    }

    #[actix_web::test]
    async fn a_rejected_password_leaves_the_token_usable() {
        // The service consumes the token, so a password refused before the service is called
        // cannot use it up: the same token then verifies with a good password.
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let refused = verify(&service, &token(), "short").await;
        assert_eq!(refused.status, 400);
        assert!(service.calls().is_empty(), "{:?}", service.calls());

        let accepted = verify(&service, &token(), GOOD_PASSWORD).await;
        assert_eq!(accepted.status, 200);
        assert_eq!(service.calls(), [format!("verify_email {}", token())]);
    }

    #[actix_web::test]
    async fn verify_email_maps_unknown_404_and_expired_410() {
        for (outcome, expected, message) in [
            (
                PublisherOutcome::UnknownToken,
                404,
                "unknown verification token",
            ),
            (
                PublisherOutcome::Expired,
                410,
                "the verification token has expired",
            ),
        ] {
            let service = StubPublisherService::new(outcome.clone());

            let answer = verify(&service, &token(), GOOD_PASSWORD).await;

            assert_eq!(answer.status, expected, "{outcome:?}");
            assert_eq!(answer.body["data"]["message"], message, "{outcome:?}");
        }
    }

    #[actix_web::test]
    async fn a_malformed_token_is_the_same_404_and_never_reaches_the_service() {
        let service = StubPublisherService::new(PublisherOutcome::Succeeds);

        let answer = verify(&service, "not-a-token", GOOD_PASSWORD).await;

        assert_eq!(answer.status, 404);
        assert_eq!(answer.body["data"]["message"], "unknown verification token");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_is_500_without_its_cause() {
        let service = StubPublisherService::new(PublisherOutcome::Fails);

        let answer = verify(&service, &token(), GOOD_PASSWORD).await;

        assert_eq!(answer.status, 500);
        assert!(!answer.body.to_string().contains(STUB_CAUSE));
    }
}
