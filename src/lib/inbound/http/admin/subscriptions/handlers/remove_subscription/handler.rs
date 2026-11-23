use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::newsletter::entities::id::SubscriptionId;
use crate::domain::newsletter::ports::dto::admin_subscription::{AdminSubscription, RemoveError};
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::admin::handlers::caller::authenticate;
use crate::inbound::http::admin::subscriptions::handlers::remove_subscription::remove_subscription_request_dto::{
    ParseRemoveSubscriptionHttpRequestError, RemoveSubscriptionRequestDto,
};
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::newsletters::handlers::newsletter_id;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

/// What a Removal answers: the Subscription and how it ended. For an already-ended Subscription,
/// its existing status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovedSubscriptionResponseDto {
    subscription_id: String,
    /// Lowercase: `removed`, or the existing ending status of one that had already ended.
    status: String,
    ended_at: Option<DateTime<Utc>>,
}

impl From<&AdminSubscription> for RemovedSubscriptionResponseDto {
    fn from(subscription: &AdminSubscription) -> Self {
        Self {
            subscription_id: subscription.subscription_id.as_uuid().to_string(),
            status: subscription.status.as_str().to_string(),
            ended_at: subscription.ended_at,
        }
    }
}

impl From<ParseRemoveSubscriptionHttpRequestError> for ApiError {
    fn from(e: ParseRemoveSubscriptionHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<RemoveError> for ApiError {
    fn from(e: RemoveError) -> Self {
        match e {
            RemoveError::Forbidden => Self::Forbidden(e.to_string()),
            RemoveError::NotFound => Self::NotFound(e.to_string()),
            RemoveError::Unknown(cause) => cause.into(),
        }
    }
}

/// The Subscription Id in a path. A malformed one names no Subscription, so it is a `404`, worded
/// as for one that is not to this Newsletter.
fn subscription_id(raw: &str) -> Result<SubscriptionId, ApiError> {
    Uuid::parse_str(raw)
        .map(SubscriptionId::from)
        .map_err(|_| ApiError::from(RemoveError::NotFound))
}

/// Ends a Subscription on an Admin's say, with an optional reason for the Audit Event. A `POST`,
/// not a `DELETE`: the row stays, and the reason needs a body, which may be empty.
#[tracing::instrument(name = "Remove subscription request", skip_all)]
pub async fn remove_subscription<A: AuthenticationServicePort, S: SubscriptionServicePort>(
    token: BearerToken,
    path: web::Path<(String, String)>,
    body: web::Bytes,
    access_service: web::Data<A>,
    subscription_service: web::Data<S>,
) -> Result<ApiSuccess<RemovedSubscriptionResponseDto>, ApiError> {
    let caller = authenticate(access_service.get_ref(), &token).await?;
    let (newsletter_id_raw, subscription_id_raw) = path.into_inner();
    let newsletter_id = newsletter_id(&newsletter_id_raw)?;
    let subscription_id = subscription_id(&subscription_id_raw)?;
    let reason = RemoveSubscriptionRequestDto::from_body(&body)?.try_into_domain()?;
    let removed = subscription_service
        .remove(&caller, &newsletter_id, &subscription_id, reason)
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        RemovedSubscriptionResponseDto::from(&removed),
    ))
}

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::SubscriptionId;
    use crate::domain::newsletter::ports::dto::admin_subscription::{
        AdminSubscription, AdminSubscriptionStatus,
    };
    use crate::inbound::http::test_support::{
        AdminSubscriptionOutcome, StubAdminSubscriptionService, send_admin_subscriptions, signed_in,
    };
    use actix_web::test::TestRequest;
    use chrono::Utc;

    fn removal(newsletter: &str, subscription: &str, body: Option<&str>) -> TestRequest {
        signed_in(
            TestRequest::post().uri(&format!(
                "/api/v1/admin/newsletters/{newsletter}/subscriptions/{subscription}/removal"
            )),
            body,
        )
    }

    fn removed() -> AdminSubscription {
        let at = Utc::now();
        AdminSubscription {
            subscription_id: SubscriptionId::new(),
            status: AdminSubscriptionStatus::Removed,
            subscribed_at: at - chrono::TimeDelta::days(1),
            ended_at: Some(at),
        }
    }

    #[actix_web::test]
    async fn removal_returns_removed() {
        let subscription = removed();
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(
            subscription.clone(),
        ));
        let newsletter = uuid::Uuid::new_v4();
        let id = subscription.subscription_id.as_uuid();

        let (code, body) = send_admin_subscriptions(
            &service,
            removal(
                &newsletter.to_string(),
                &id.to_string(),
                Some(r#"{"reason":"  test subscriber "}"#),
            ),
        )
        .await;

        assert_eq!(code, 200);
        let data = &body["data"];
        assert_eq!(data["subscription_id"], id.to_string());
        assert_eq!(data["status"], "removed");
        assert!(data["ended_at"].is_string());
        assert_eq!(data.as_object().unwrap().len(), 3);
        assert_eq!(
            service.calls(),
            [format!("remove {newsletter} {id} test subscriber")]
        );
    }

    #[actix_web::test]
    async fn a_removal_needs_no_reason_or_body() {
        let subscription = removed();
        let id = subscription.subscription_id.as_uuid();
        let newsletter = uuid::Uuid::new_v4();
        for body in [
            None,
            Some("{}"),
            Some(r#"{"reason":null}"#),
            Some(r#"{"reason":""}"#),
            Some(r#"{"reason":"   \t "}"#),
        ] {
            let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(
                subscription.clone(),
            ));

            let (code, _) = send_admin_subscriptions(
                &service,
                removal(&newsletter.to_string(), &id.to_string(), body),
            )
            .await;

            assert_eq!(code, 200, "{body:?}");
            assert_eq!(service.calls(), [format!("remove {newsletter} {id} -")]);
        }
    }

    #[actix_web::test]
    async fn a_too_long_reason_is_400() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(removed()));
        let body = serde_json::json!({ "reason": "a".repeat(501) }).to_string();

        let (code, _) = send_admin_subscriptions(
            &service,
            removal(
                &uuid::Uuid::new_v4().to_string(),
                &uuid::Uuid::new_v4().to_string(),
                Some(&body),
            ),
        )
        .await;

        assert_eq!(code, 400);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_body_that_is_not_json_is_400() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(removed()));

        let (code, _) = send_admin_subscriptions(
            &service,
            removal(
                &uuid::Uuid::new_v4().to_string(),
                &uuid::Uuid::new_v4().to_string(),
                Some("not json"),
            ),
        )
        .await;

        assert_eq!(code, 400);
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn removal_on_another_newsletter_is_404() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::NotFound);

        let (code, _) = send_admin_subscriptions(
            &service,
            removal(
                &uuid::Uuid::new_v4().to_string(),
                &uuid::Uuid::new_v4().to_string(),
                None,
            ),
        )
        .await;

        assert_eq!(code, 404);
        assert_eq!(service.calls().len(), 1);
    }

    #[actix_web::test]
    async fn a_malformed_id_is_404_without_calling_the_service() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Fails);
        let valid = uuid::Uuid::new_v4().to_string();

        for (newsletter, subscription) in [("nope", valid.as_str()), (valid.as_str(), "nope")] {
            let (code, _) =
                send_admin_subscriptions(&service, removal(newsletter, subscription, None)).await;

            assert_eq!(code, 404);
        }
        assert!(service.calls().is_empty());
    }

    #[actix_web::test]
    async fn a_caller_who_may_not_manage_newsletters_gets_403() {
        let service = StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Forbidden);

        let (code, _) = send_admin_subscriptions(
            &service,
            removal(
                &uuid::Uuid::new_v4().to_string(),
                &uuid::Uuid::new_v4().to_string(),
                None,
            ),
        )
        .await;

        assert_eq!(code, 403);
    }
}
