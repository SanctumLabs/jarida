use crate::domain::newsletter::ports::dto::confirm_request::ConfirmError;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use crate::inbound::http::subscriptions::handlers::confirm::confirm_request_dto::{
    ConfirmRequestDto, ParseConfirmHttpRequestError,
};
use crate::inbound::http::subscriptions::handlers::dto::subscription_dto::SubscriptionResponseDto;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseConfirmHttpRequestError> for ApiError {
    fn from(e: ParseConfirmHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

/// An unknown Confirmation Token is a 404, not a 401: the token names a confirmation that does
/// not exist, and there are no credentials the client could present to change that (a 401 would
/// also oblige us to send a `WWW-Authenticate` challenge). An Expired Subscription is a 410: the
/// token is known, but what it confirmed is gone for good, and Subscribing again is the way on.
/// A Deleted Newsletter is a 410 too: the Newsletter is gone, though a Restore would bring it back.
/// An Ended Subscription is a 410 as well: it is over for good, and an old Confirmation Token must
/// not revive it.
impl From<ConfirmError> for ApiError {
    fn from(e: ConfirmError) -> Self {
        match e {
            ConfirmError::UnknownToken => Self::NotFound(e.to_string()),
            ConfirmError::NewsletterDeleted | ConfirmError::Expired(_) | ConfirmError::Ended => {
                Self::Gone(e.to_string())
            }
            ConfirmError::Unknown(cause) => cause.into(),
        }
    }
}

pub async fn confirm<S: SubscriptionServicePort>(
    query: web::Query<ConfirmRequestDto>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<SubscriptionResponseDto>, ApiError> {
    let domain_req = query.try_into_domain()?;
    let subscription = subscription_service.confirm(&domain_req).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        SubscriptionResponseDto::from(&subscription),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::NewsletterId;
    use crate::domain::newsletter::entities::subscriber::Subscriber;
    use crate::domain::newsletter::entities::subscription::{Subscription, SubscriptionExpired};
    use crate::domain::newsletter::ports::dto::confirm_request::{ConfirmError, ConfirmRequest};
    use crate::domain::newsletter::ports::dto::subscribe_request::{
        SubscribeError, SubscribeRequest,
    };
    use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
    use crate::domain::newsletter::values::confirmation_window::ConfirmationWindow;
    use crate::domain::newsletter::values::email::EmailAddress;
    use crate::domain::newsletter::values::subscriber_name::SubscriberName;
    use crate::inbound::http::api::ApiV1;
    use crate::inbound::http::test_support::{
        UnusedAccessService, UnusedNewsletterService, UnusedPublisherService,
        unimplemented_unsubscribe_and_removal_operations,
    };
    use actix_web::{App, test, web};
    use anyhow::anyhow;
    use chrono::Utc;

    /// Stub adapter for [SubscriptionServicePort] that answers every confirmation the same way.
    #[derive(Debug, Clone)]
    enum StubService {
        Confirms,
        UnknownToken,
        NewsletterDeleted,
        Expired,
        Ended,
        Fails,
    }

    impl SubscriptionServicePort for StubService {
        async fn subscribe(&self, _: &SubscribeRequest) -> Result<Subscription, SubscribeError> {
            unimplemented!("the confirm handler never subscribes")
        }

        async fn confirm(&self, _: &ConfirmRequest) -> Result<Subscription, ConfirmError> {
            match self {
                StubService::Confirms => {
                    let mut subscription = Subscription::pending(
                        Subscriber::new(
                            SubscriberName::new("le guin").unwrap(),
                            EmailAddress::new("ursula@example.com").unwrap(),
                        ),
                        NewsletterId::new(),
                    );
                    subscription
                        .confirm(&Utc::now(), &ConfirmationWindow::from_hours(24).unwrap())
                        .unwrap();
                    Ok(subscription)
                }
                StubService::UnknownToken => Err(ConfirmError::UnknownToken),
                StubService::NewsletterDeleted => Err(ConfirmError::NewsletterDeleted),
                StubService::Expired => Err(SubscriptionExpired {
                    expired_at: Utc::now(),
                }
                .into()),
                StubService::Ended => Err(ConfirmError::Ended),
                StubService::Fails => Err(anyhow!("connection refused").into()),
            }
        }

        unimplemented_unsubscribe_and_removal_operations!();
    }

    /// GETs the confirm route with `query` against `service`; returns the status and body.
    async fn get_confirm(service: StubService, query: &str) -> (u16, String) {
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
        let request = test::TestRequest::get()
            .uri(&format!("/api/v1/subscriptions/confirm{query}"))
            .to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status().as_u16();
        let body = test::read_body(response).await;
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    const VALID_QUERY: &str = "?token=0123456789abcdef0123456789abcdef";

    #[actix_web::test]
    async fn a_valid_token_returns_the_confirmed_subscription() {
        let (status, body) = get_confirm(StubService::Confirms, VALID_QUERY).await;

        assert_eq!(status, 200);
        assert!(body.contains(r#""status":"confirmed""#), "{body}");
        assert!(body.contains(r#""email":"ursula@example.com""#), "{body}");
    }

    #[actix_web::test]
    async fn an_unknown_token_returns_404() {
        let (status, _) = get_confirm(StubService::UnknownToken, VALID_QUERY).await;
        assert_eq!(status, 404);
    }

    #[actix_web::test]
    async fn an_expired_subscription_returns_410_with_the_reason() {
        let (status, body) = get_confirm(StubService::Expired, VALID_QUERY).await;

        assert_eq!(status, 410);
        assert!(body.contains("expired"), "{body}");
    }

    #[actix_web::test]
    async fn confirming_for_a_deleted_newsletter_is_410() {
        let (status, body) = get_confirm(StubService::NewsletterDeleted, VALID_QUERY).await;

        assert_eq!(status, 410);
        assert!(
            body.contains("this newsletter is no longer available"),
            "{body}"
        );
    }

    #[actix_web::test]
    async fn confirming_an_ended_subscription_is_410() {
        let (status, body) = get_confirm(StubService::Ended, VALID_QUERY).await;

        assert_eq!(status, 410);
        assert!(body.contains("this subscription has ended"), "{body}");
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let (status, body) = get_confirm(StubService::Fails, VALID_QUERY).await;

        assert_eq!(status, 500);
        assert!(!body.contains("connection refused"), "{body}");
    }

    #[actix_web::test]
    async fn a_malformed_token_returns_400_with_the_reason() {
        for query in [
            "?token=",
            "?token=not-a-token",
            "?token=0123456789ABCDEF0123456789ABCDEF",
        ] {
            let (status, body) = get_confirm(StubService::Confirms, query).await;
            assert_eq!(status, 400, "{query}");
            assert!(
                body.contains("confirmation token must be 32 lowercase hexadecimal characters"),
                "{query} -> {body}"
            );
        }
    }

    #[actix_web::test]
    async fn a_missing_token_returns_400() {
        for query in ["", "?tokn=0123456789abcdef0123456789abcdef"] {
            let (status, _) = get_confirm(StubService::Confirms, query).await;
            assert_eq!(status, 400, "{query}");
        }
    }
}
