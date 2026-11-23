pub mod lookup_subscription;
pub mod remove_subscription;

#[cfg(test)]
mod tests {
    use crate::domain::newsletter::entities::id::SubscriptionId;
    use crate::domain::newsletter::ports::dto::admin_subscription::{
        AdminSubscription, AdminSubscriptionStatus,
    };
    use crate::inbound::http::test_support::{
        AdminSubscriptionOutcome, StubAdminSubscriptionService, send_admin_subscriptions,
    };
    use actix_web::test::TestRequest;
    use chrono::Utc;

    #[actix_web::test]
    async fn both_routes_without_a_token_are_401() {
        let service =
            StubAdminSubscriptionService::new(AdminSubscriptionOutcome::Shows(AdminSubscription {
                subscription_id: SubscriptionId::new(),
                status: AdminSubscriptionStatus::Removed,
                subscribed_at: Utc::now(),
                ended_at: Some(Utc::now()),
            }));
        let newsletter = uuid::Uuid::new_v4();
        let subscription = uuid::Uuid::new_v4();
        let base = format!("/api/v1/admin/newsletters/{newsletter}/subscriptions");
        let routes = [
            (format!("{base}/lookup"), r#"{"email":"a@example.com"}"#),
            (format!("{base}/{subscription}/removal"), "{}"),
        ];

        for (uri, body) in routes {
            let request = TestRequest::post()
                .uri(&uri)
                .insert_header(("Content-Type", "application/json"))
                .set_payload(body);

            let (status, _) = send_admin_subscriptions(&service, request).await;

            assert_eq!(status, 401, "{uri}");
        }
        assert!(service.calls().is_empty());
    }
}
