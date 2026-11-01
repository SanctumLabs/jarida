use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::subscriptions::subscriptions_api;
use actix_web::{Scope, web};

pub struct ApiV1;

impl ApiV1 {
    /// The `/api/v1` scope, with the services its handlers depend on registered as app data.
    ///
    /// Registration and routes share the type parameter `S`, so every `web::Data<S>` a handler
    /// extracts is guaranteed to be registered.
    pub fn scope<S: SubscriptionServicePort>(subscription_service: web::Data<S>) -> Scope {
        web::scope("/api/v1")
            .app_data(subscription_service)
            .service(subscriptions_api::SubscriptionsApiV1::routes::<S>())
    }
}
