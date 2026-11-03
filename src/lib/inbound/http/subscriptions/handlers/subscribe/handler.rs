use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use crate::inbound::http::subscriptions::handlers::dto::subscription_dto::SubscriptionResponseDto;
use crate::inbound::http::subscriptions::handlers::subscribe::subscribe_request_dto::{
    ParseSubscribeHttpRequestError, SubscribeRequestDto,
};
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::Utc;

impl From<ParseSubscribeHttpRequestError> for ApiError {
    fn from(e: ParseSubscribeHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<SubscribeError> for ApiError {
    fn from(e: SubscribeError) -> Self {
        match e {
            SubscribeError::Duplicate { .. } | SubscribeError::ChangedConcurrently { .. } => {
                Self::Conflict(e.to_string())
            }
            SubscribeError::TooManyConfirmationRequests { retry_at, .. } => {
                // Round up, so a client that waits exactly this long is allowed.
                let wait = retry_at - Utc::now();
                let seconds = (wait.num_milliseconds().max(0) as u64).div_ceil(1000);
                Self::TooManyRequests {
                    message: e.to_string(),
                    retry_after_seconds: seconds,
                }
            }
            SubscribeError::Unknown(cause) => cause.into(),
        }
    }
}

#[tracing::instrument(
    name = "Adding a new subscriber",
    skip(request, subscription_service),
    fields(
        request = %request.0
    )
)]
pub async fn subscribe<S: SubscriptionServicePort>(
    request: web::Json<SubscribeRequestDto>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<SubscriptionResponseDto>, ApiError> {
    tracing::info!("Received subscription request");
    let domain_req = request.try_into_domain()?;
    let subscription = subscription_service.subscribe(&domain_req).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        SubscriptionResponseDto::from(&subscription),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::Subscription;
    use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::inbound::http::api::ApiV1;
    use actix_web::{App, test, web};
    use anyhow::anyhow;
    use chrono::{TimeDelta, Utc};

    /// Stub adapter for [SubscriptionServicePort] that answers every request the same way.
    #[derive(Debug, Clone)]
    enum StubService {
        Subscribes,
        Duplicate,
        TooManyConfirmationRequests,
        Fails,
    }

    impl SubscriptionServicePort for StubService {
        async fn subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
            match self {
                StubService::Subscribes => Ok(Subscription::pending(Subscriber::new(
                    req.name().clone(),
                    req.email().clone(),
                ))),
                StubService::Duplicate => Err(SubscribeError::Duplicate {
                    email: req.email().clone(),
                }),
                StubService::TooManyConfirmationRequests => {
                    Err(SubscribeError::TooManyConfirmationRequests {
                        email: req.email().clone(),
                        retry_at: Utc::now() + TimeDelta::seconds(120),
                    })
                }
                StubService::Fails => Err(anyhow!("connection refused").into()),
            }
        }

        async fn confirm(&self, _: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
            unimplemented!("the subscribe handler never confirms")
        }
    }

    /// POSTs `body` to the subscribe route backed by `service`; returns the status and body.
    async fn post_subscribe(service: StubService, body: &'static str) -> (u16, String) {
        let app =
            test::init_service(App::new().service(ApiV1::scope(web::Data::new(service)))).await;
        let request = test::TestRequest::post()
            .uri("/api/v1/subscriptions")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    const VALID_BODY: &str = r#"{"name": "le guin", "email": "ursula@example.com"}"#;

    #[actix_web::test]
    async fn a_valid_request_returns_the_pending_subscription() {
        let (status, body) = post_subscribe(StubService::Subscribes, VALID_BODY).await;

        assert_eq!(status, 200);
        assert!(body.contains(r#""status":"pending""#), "{body}");
        assert!(body.contains(r#""email":"ursula@example.com""#), "{body}");
    }

    #[actix_web::test]
    async fn a_duplicate_subscription_returns_409() {
        let (status, _) = post_subscribe(StubService::Duplicate, VALID_BODY).await;
        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn too_many_confirmation_requests_returns_429_with_retry_after() {
        let app = test::init_service(App::new().service(ApiV1::scope(web::Data::new(
            StubService::TooManyConfirmationRequests,
        ))))
        .await;
        let request = test::TestRequest::post()
            .uri("/api/v1/subscriptions")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(VALID_BODY)
            .to_request();

        let response = test::call_service(&app, request).await;

        assert_eq!(response.status().as_u16(), 429);
        let retry_after: u64 = response
            .headers()
            .get("Retry-After")
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((119..=120).contains(&retry_after), "{retry_after}");
        let body = String::from_utf8(test::read_body(response).await.to_vec()).unwrap();
        assert!(body.contains("too many confirmation requests"), "{body}");
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let (status, body) = post_subscribe(StubService::Fails, VALID_BODY).await;

        assert_eq!(status, 500);
        assert!(!body.contains("connection refused"), "{body}");
    }

    #[actix_web::test]
    async fn invalid_fields_return_400_with_the_reason() {
        let cases = [
            (
                r#"{"name": "", "email": "ursula@example.com"}"#,
                "subscriber name must not be empty",
            ),
            (
                r#"{"name": "Ursula <b>", "email": "ursula@example.com"}"#,
                "subscriber name must not contain '<'",
            ),
            (
                r#"{"name": "Ursula", "email": "definitely-not-an-email"}"#,
                "is not a valid email address",
            ),
        ];

        for (body, reason) in cases {
            let (status, response) = post_subscribe(StubService::Subscribes, body).await;
            assert_eq!(status, 400, "{body}");
            assert!(response.contains(reason), "{body} -> {response}");
        }
    }

    #[actix_web::test]
    async fn missing_fields_return_400() {
        for body in [
            r#"{"name": "le guin"}"#,
            r#"{"email": "ursula@example.com"}"#,
            "{}",
        ] {
            let (status, _) = post_subscribe(StubService::Subscribes, body).await;
            assert_eq!(status, 400, "{body}");
        }
    }
}
