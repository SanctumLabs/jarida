use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::ports::dto::admin_subscription::{AdminSubscription, LookupError};
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::subscriptions::handlers::lookup_subscription::lookup_subscription_request_dto::{
    LookupSubscriptionRequestDto, ParseLookupSubscriptionHttpRequestError,
};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// What an Admin Lookup shows of a Subscription. No Subscriber Name and no other Newsletters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LookedUpSubscriptionResponseDto {
    subscription_id: String,
    /// Lowercase: `pending`, `expired`, `confirmed`, `unsubscribed`, `removed` or `closed`.
    status: String,
    subscribed_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
}

impl From<&AdminSubscription> for LookedUpSubscriptionResponseDto {
    fn from(subscription: &AdminSubscription) -> Self {
        Self {
            subscription_id: subscription.subscription_id.as_uuid().to_string(),
            status: subscription.status.as_str().to_string(),
            subscribed_at: subscription.subscribed_at,
            ended_at: subscription.ended_at,
        }
    }
}

impl From<ParseLookupSubscriptionHttpRequestError> for ApiError {
    fn from(e: ParseLookupSubscriptionHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<LookupError> for ApiError {
    fn from(e: LookupError) -> Self {
        match e {
            LookupError::Forbidden => Self::Forbidden(e.to_string()),
            LookupError::NotFound => Self::NotFound(e.to_string()),
            LookupError::Unknown(cause) => cause.into(),
        }
    }
}

/// Finds a Subscriber's latest Subscription to a Newsletter by Email Address, for an Admin. A
/// `POST`, so the address stays out of URLs and access logs.
#[tracing::instrument(name = "Look up subscription request", skip_all)]
pub async fn lookup_subscription<A: AuthenticationServicePort, S: SubscriptionServicePort>(
    token: BearerToken,
    id: web::Path<String>,
    request: web::Json<LookupSubscriptionRequestDto>,
    access_service: web::Data<A>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<LookedUpSubscriptionResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let newsletter_id = newsletter_id(&id)?;
    let email = request.try_into_domain()?;
    let subscription = subscription_service
        .lookup(&caller, &newsletter_id, &email)
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        LookedUpSubscriptionResponseDto::from(&subscription),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::SubscriptionId;
    use crate::domain::newsletter::ports::dto::admin_subscription::{
        AdminSubscription, AdminSubscriptionStatus,
    };
    use crate::inbound::http::test_support::{
        AdminSubscriptionOutcome, STUB_CAUSE, StubAdminSubscriptionService,
        send_admin_subscriptions, signed_in,
    };
    use actix_web::test::TestRequest;
    use chrono::Utc;

    fn lookup(newsletter: &str, body: serde_json::Value) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!(
                "/api/v1/admin/newsletters/{newsletter}/subscriptions/lookup"
            )),
            Some(&body.to_string()),
        )
    }

    fn shown(status: AdminSubscriptionStatus) -> AdminSubscription {
        let subscribed_at = Utc::now();
        AdminSubscription {
            subscription_id: SubscriptionId::new(),
            status,
            subscribed_at,
            ended_at: (status == AdminSubscriptionStatus::Removed).then_some(subscribed_at),
        }
    }

    #[actix_web::test]
    async fn lookup_returns_the_subscription() {
        for status in [
            AdminSubscriptionStatus::Pending,
            AdminSubscriptionStatus::Expired,
            AdminSubscriptionStatus::Confirmed,
            AdminSubscriptionStatus::Removed,
        ] {
            let subscription = shown(status);
            let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(
                subscription.clone(),
            ));
            let newsletter = uuid::Uuid::new_v4();

            let (code, body) = send_admin_subscriptions(
                &service,
                lookup(
                    &newsletter.to_string(),
                    serde_json::json!({ "email": "ursula@example.com" }),
                ),
            )
            .await;

            assert_eq!(code, 200);
            let data = &body["data"];
            assert_eq!(
                data["subscription_id"],
                subscription.subscription_id.as_uuid().to_string()
            );
            assert_eq!(data["status"], status.as_str());
            assert_eq!(
                data["subscribed_at"]
                    .as_str()
                    .unwrap()
                    .parse::<chrono::DateTime<Utc>>()
                    .unwrap(),
                subscription.subscribed_at
            );
            assert_eq!(data["ended_at"].is_null(), subscription.ended_at.is_none());
            assert_eq!(data.as_object().unwrap().len(), 4);
            assert_eq!(
                service.calls(),
                [format!("lookup {newsletter} ursula@example.com")]
            );
        }
    }

    #[actix_web::test]
    async fn lookup_of_an_unknown_email_is_404() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::NotFound);

        let (code, _) = send_admin_subscriptions(
            &service,
            lookup(
                &uuid::Uuid::new_v4().to_string(),
                serde_json::json!({ "email": "nobody@example.com" }),
            ),
        )
        .await;

        assert_eq!(code, 404);
    }

    #[actix_web::test]
    async fn a_malformed_newsletter_id_is_404_without_calling_the_service() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Fails);

        let (code, _) = send_admin_subscriptions(
            &service,
            lookup(
                "not-a-uuid",
                serde_json::json!({ "email": "a@example.com" }),
            ),
        )
        .await;

        assert_eq!(code, 404);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn an_invalid_lookup_email_is_400() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Fails);

        let (code, _) = send_admin_subscriptions(
            &service,
            lookup(
                &uuid::Uuid::new_v4().to_string(),
                serde_json::json!({ "email": "not-an-email" }),
            ),
        )
        .await;

        assert_eq!(code, 400);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Forbidden);

        let (code, _) = send_admin_subscriptions(
            &service,
            lookup(
                &uuid::Uuid::new_v4().to_string(),
                serde_json::json!({ "email": "a@example.com" }),
            ),
        )
        .await;

        assert_eq!(code, 403);
    }

    #[actix_web::test]
    async fn an_unknown_failure_returns_500_without_its_cause() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Fails);

        let (code, body) = send_admin_subscriptions(
            &service,
            lookup(
                &uuid::Uuid::new_v4().to_string(),
                serde_json::json!({ "email": "a@example.com" }),
            ),
        )
        .await;

        assert_eq!(code, 500);
        assert!(!body.to_string().contains(STUB_CAUSE));
    }
}
