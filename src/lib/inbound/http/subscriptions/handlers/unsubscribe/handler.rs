use crate::domain::newsletter::ports::dto::unsubscribe::{UnsubscribeError, Unsubscribed};
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use crate::inbound::http::subscriptions::handlers::unsubscribe::unsubscribe_request_dto::{
    ParseUnsubscribeHttpRequestError, UnsubscribeRequestDto,
};
use actix_web::http::StatusCode;
use actix_web::web;
use serde::Serialize;

/// What an Unsubscribe answers: the Newsletter and how the Subscription ended. Nothing about the
/// Subscriber.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnsubscribedResponseDto {
    newsletter_id: String,
    newsletter_name: String,
    /// Lowercase, as stored: `unsubscribed`, `removed` or `closed`.
    status: String,
}

impl From<&Unsubscribed> for UnsubscribedResponseDto {
    fn from(unsubscribed: &Unsubscribed) -> Self {
        Self {
            newsletter_id: unsubscribed.newsletter_id.as_uuid().to_string(),
            newsletter_name: unsubscribed.newsletter_name.to_string(),
            status: unsubscribed.status.to_string(),
        }
    }
}

/// A malformed token cannot have been issued, so it is the same `404`, with the same body, as a
/// token that was not issued for any Subscription: a client learns nothing about which it was.
impl From<ParseUnsubscribeHttpRequestError> for ApiError {
    fn from(_: ParseUnsubscribeHttpRequestError) -> Self {
        Self::NotFound(UnsubscribeError::UnknownToken.to_string())
    }
}

impl From<UnsubscribeError> for ApiError {
    fn from(e: UnsubscribeError) -> Self {
        match e {
            UnsubscribeError::UnknownToken => Self::NotFound(e.to_string()),
            UnsubscribeError::Unknown(cause) => cause.into(),
        }
    }
}

/// Unsubscribes with the token in the body. A `POST` only: the email link opens a page, and this
/// separate, deliberate request is what ends the Subscription, so a link prefetcher cannot.
#[tracing::instrument(name = "Unsubscribe request", skip_all)]
pub async fn unsubscribe<S: SubscriptionServicePort>(
    request: web::Json<UnsubscribeRequestDto>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<UnsubscribedResponseDto>, ApiError> {
    let token = request.try_into_domain()?;
    let unsubscribed = subscription_service.unsubscribe(&token).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        UnsubscribedResponseDto::from(&unsubscribed),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::{NewsletterId, SubscriptionId};
    use crate::domain::newsletter::ports::dto::unsubscribe::Unsubscribed;
    use crate::domain::newsletter::values::newsletter_name::NewsletterName;
    use crate::domain::newsletter::values::subscription_status::SubscriptionStatus;
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        STUB_CAUSE, StubUnsubscribeService, UnsubscribeOutcome, UnusedAccessService,
        UnusedNewsletterService, UnusedPublisherService,
    };
    use actix_web::{App, test, web};

    fn token() -> String {
        format!(
            "{}.c2lnbmF0dXJl",
            SubscriptionId::new().as_uuid().hyphenated()
        )
    }

    fn ending(status: SubscriptionStatus) -> (Unsubscribed, String) {
        let newsletter_id = NewsletterId::new();
        let id = newsletter_id.as_uuid().to_string();
        (
            Unsubscribed {
                newsletter_id,
                newsletter_name: NewsletterName::new("Weekly Rust").unwrap(),
                status,
            },
            id,
        )
    }

    /// Sends `request` to the real `ApiV1::scope` over `service`; returns the status and body.
    async fn send(service: &StubUnsubscribeService, request: test::TestRequest) -> (u16, String) {
        let app = test::init_service(App::new().service(ApiV1::scope(
            web::Data::new(service.clone()),
            web::Data::new(UnusedAccessService),
            web::Data::new(UnusedNewsletterService),
            web::Data::new(UnusedPublisherService),
            web::Data::new(crate::inbound::http::test_support::UnusedIssueService),
            web::Data::new(crate::inbound::http::test_support::UnusedDeadMessageService),
            crate::inbound::http::test_support::pending_sign_ups(),
            crate::inbound::http::test_support::sign_up_ip_limit(),
        )))
        .await;
        let response = test::call_service(&app, request.to_request()).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    fn post(body: serde_json::Value) -> test::TestRequest {
        test::TestRequest::post()
            .uri("/api/v1/subscriptions/unsubscribe")
            .set_json(body)
    }

    #[actix_web::test]
    async fn unsubscribing_returns_the_newsletter_and_status() {
        let (unsubscribed, id) = ending(SubscriptionStatus::Unsubscribed);
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::Ends(unsubscribed));
        let token = token();

        let (status, body) = send(&service, post(serde_json::json!({ "token": token }))).await;

        assert_eq!(status, 200);
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let data = &json["data"];
        assert_eq!(data["newsletter_id"], id.as_str());
        assert_eq!(data["newsletter_name"], "Weekly Rust");
        assert_eq!(data["status"], "unsubscribed");
        assert_eq!(service.calls(), vec![token]);
    }

    #[actix_web::test]
    async fn an_already_ended_subscription_returns_its_status() {
        for (ended, text) in [
            (SubscriptionStatus::Removed, "removed"),
            (SubscriptionStatus::Closed, "closed"),
        ] {
            let (unsubscribed, _) = ending(ended);
            let service = StubUnsubscribeService::new(UnsubscribeOutcome::Ends(unsubscribed));

            let (status, body) =
                send(&service, post(serde_json::json!({ "token": token() }))).await;

            assert_eq!(status, 200, "{text}");
            assert!(body.contains(&format!(r#""status":"{text}""#)), "{body}");
        }
    }

    #[actix_web::test]
    async fn malformed_and_unknown_tokens_are_the_same_404() {
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::UnknownToken);

        let (unknown_status, unknown_body) =
            send(&service, post(serde_json::json!({ "token": token() }))).await;
        assert_eq!(unknown_status, 404);

        for malformed in ["", "not-a-token", "no-dot", "a.b", "....."] {
            let (status, body) =
                send(&service, post(serde_json::json!({ "token": malformed }))).await;
            assert_eq!(status, 404, "{malformed}");
            assert_eq!(body, unknown_body, "{malformed}");
        }
        // Malformed tokens never reach the service; only the well-formed unknown one did.
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn a_get_to_the_unsubscribe_path_does_nothing() {
        let (unsubscribed, _) = ending(SubscriptionStatus::Unsubscribed);
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::Ends(unsubscribed));
        let uri = format!("/api/v1/subscriptions/unsubscribe?token={}", token());

        let (status, _) = send(&service, test::TestRequest::get().uri(&uri)).await;

        assert!(status == 404 || status == 405, "{status}");
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let service = StubUnsubscribeService::new(UnsubscribeOutcome::Fails);

        let (status, body) = send(&service, post(serde_json::json!({ "token": token() }))).await;

        assert_eq!(status, 500);
        assert!(!body.contains(STUB_CAUSE), "{body}");
    }
}
