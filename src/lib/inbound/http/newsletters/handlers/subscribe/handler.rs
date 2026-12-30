use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeError;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::newsletters::handlers::subscribe::subscribe_request_dto::{
    ParseSubscribeHttpRequestError, SubscribeRequestDto,
};
use crate::inbound::http::newsletters::handlers::subscribe::subscribe_response_dto::SubscribeResponseDto;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseSubscribeHttpRequestError> for ApiError {
    fn from(e: ParseSubscribeHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// A Newsletter that is not Published is a `404`, whether it is a Draft, Deleted or unknown, so
/// the public cannot tell them apart.
impl From<SubscribeError> for ApiError {
    fn from(e: SubscribeError) -> Self {
        match e {
            SubscribeError::NewsletterUnavailable => Self::NotFound(e.to_string()),
            SubscribeError::Duplicate { .. } | SubscribeError::ChangedConcurrently { .. } => {
                Self::Conflict(e.to_string())
            }
            SubscribeError::TooManyConfirmationRequests { retry_at, .. } => {
                Self::too_many_requests(e.to_string(), retry_at)
            }
            SubscribeError::Unknown(cause) => cause.into(),
        }
    }
}

/// Subscribes to the Newsletter `{id}`, and answers `202 Accepted`: the Subscription is Pending
/// until its Subscriber confirms it from the email. A new Subscription and a resend answer alike.
#[tracing::instrument(name = "Subscribe request", skip_all)]
pub async fn subscribe<S: SubscriptionServicePort>(
    id: web::Path<String>,
    request: web::Json<SubscribeRequestDto>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<SubscribeResponseDto>, ApiError> {
    let newsletter_id = newsletter_id(&id)?;
    let domain_req = request.try_into_domain(newsletter_id)?;
    let subscription = subscription_service.subscribe(&domain_req).await?;

    Ok(ApiSuccess::new(
        StatusCode::ACCEPTED,
        SubscribeResponseDto::from(&subscription),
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
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        UnusedAccessService, UnusedNewsletterService, UnusedPublisherService,
        unimplemented_unsubscribe_and_removal_operations,
    };
    use actix_web::{App, test, web};
    use anyhow::anyhow;
    use chrono::{TimeDelta, Utc};

    /// Stub adapter for [SubscriptionServicePort] that answers every request the same way.
    #[derive(Debug, Clone)]
    enum StubService {
        Subscribes,
        /// The email belongs to a Subscriber stored under another name: the first name wins.
        SubscribesStoredSubscriber,
        NewsletterUnavailable,
        Duplicate,
        TooManyConfirmationRequests,
        Fails,
    }

    impl SubscriptionServicePort for StubService {
        async fn subscribe(&self, req: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
            match self {
                StubService::Subscribes => Ok(Subscription::pending(
                    Subscriber::new(req.name().clone(), req.email().clone()),
                    *req.newsletter_id(),
                )),
                StubService::SubscribesStoredSubscriber => Ok(Subscription::pending(
                    Subscriber::new(
                        SubscriberName::new(STORED_NAME).unwrap(),
                        req.email().clone(),
                    ),
                    *req.newsletter_id(),
                )),
                StubService::NewsletterUnavailable => Err(SubscribeError::NewsletterUnavailable),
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

        unimplemented_unsubscribe_and_removal_operations!();
    }

    const NEWSLETTER_ID: &str = "6f1c3d1e-8a4b-4c55-9a0e-3b1f2c4d5e6f";
    const STORED_NAME: &str = "Victim Stored";

    fn subscribe_request(uri: &str, body: &str) -> test::TestRequest {
        test::TestRequest::post()
            .uri(uri)
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body.to_string())
    }

    /// POSTs `body` to `uri` against `service`; returns the status and body.
    async fn post(service: StubService, uri: &str, body: &str) -> (u16, String) {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(service),
            web::Data::new(UnusedAccessService),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let response = test::call_service(&app, subscribe_request(uri, body).to_request()).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// POSTs `body` to the subscribe route of [NEWSLETTER_ID] backed by `service`.
    async fn post_subscribe(service: StubService, body: &str) -> (u16, String) {
        post(
            service,
            &format!("/api/v1/newsletters/{NEWSLETTER_ID}/subscriptions"),
            body,
        )
        .await
    }

    const VALID_BODY: &str = r#"{"name": "le guin", "email": "ursula@example.com"}"#;

    #[actix_web::test]
    async fn subscribing_by_id_answers_202_with_only_the_newsletter_and_status() {
        let (status, body) = post_subscribe(StubService::Subscribes, VALID_BODY).await;

        assert_eq!(status, 202);
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            json["data"],
            serde_json::json!({ "newsletter_id": NEWSLETTER_ID, "status": "pending" }),
            "{body}"
        );
    }

    /// Anyone can Subscribe with someone else's email address. The response must not tell them
    /// the stored Subscriber Name, nor any id that names the Subscriber or the Subscription.
    #[actix_web::test]
    async fn subscribing_with_a_stored_email_reveals_neither_the_stored_name_nor_any_id() {
        let (status, body) = post_subscribe(
            StubService::SubscribesStoredSubscriber,
            r#"{"name": "Mallory", "email": "victim@example.com"}"#,
        )
        .await;

        assert_eq!(status, 202);
        assert!(!body.contains(STORED_NAME), "{body}");
        assert!(!body.contains("subscriber_id"), "{body}");
        assert!(!body.contains(r#""id""#), "{body}");
        assert!(!body.contains("subscribed_at"), "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let mut keys: Vec<&str> = json["data"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["newsletter_id", "status"], "{body}");
    }

    /// Draft, Deleted and unknown Newsletters look the same to the public.
    #[actix_web::test]
    async fn subscribing_to_an_unavailable_newsletter_is_404() {
        let (status, body) = post_subscribe(StubService::NewsletterUnavailable, VALID_BODY).await;

        assert_eq!(status, 404);
        assert!(body.contains("newsletter not found"), "{body}");
    }

    #[actix_web::test]
    async fn a_malformed_newsletter_id_is_404() {
        for id in ["not-a-uuid", "123", "6f1c3d1e-8a4b-4c55-9a0e"] {
            let (status, body) = post(
                StubService::Subscribes,
                &format!("/api/v1/newsletters/{id}/subscriptions"),
                VALID_BODY,
            )
            .await;

            assert_eq!(status, 404, "{id}");
            assert!(body.contains("newsletter not found"), "{id} -> {body}");
        }
    }

    #[actix_web::test]
    async fn the_old_subscribe_route_is_gone() {
        let (status, _) = post(StubService::Subscribes, "/api/v1/subscriptions", VALID_BODY).await;
        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn a_duplicate_subscription_returns_409() {
        let (status, _) = post_subscribe(StubService::Duplicate, VALID_BODY).await;
        assert_eq!(status, 409);
    }

    #[actix_web::test]
    async fn too_many_confirmation_requests_returns_429_with_retry_after() {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(StubService::TooManyConfirmationRequests),
            web::Data::new(UnusedAccessService),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let request = subscribe_request(
            &format!("/api/v1/newsletters/{NEWSLETTER_ID}/subscriptions"),
            VALID_BODY,
        )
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
