use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::admin::admin_api;
use crate::inbound::http::auth::auth_api;
use crate::inbound::http::newsletters::newsletters_api;
use crate::inbound::http::publisher::publisher_api;
use crate::inbound::http::publishers::publishers_api;
use crate::inbound::http::subscriptions::subscriptions_api;
use actix_web::{Scope, web};

pub struct ApiV1;

impl ApiV1 {
    /// The `/api/v1` scope, with the services its handlers depend on registered as app data.
    ///
    /// Registration and routes share the type parameters `S`, `A`, `N` and `P`, so every
    /// `web::Data` a handler extracts is guaranteed to be registered.
    pub fn scope<S, A, N, P>(
        subscription_service: web::Data<S>,
        access_service: web::Data<A>,
        newsletter_service: web::Data<N>,
        publisher_service: web::Data<P>,
    ) -> Scope
    where
        S: SubscriptionServicePort,
        A: AuthenticationServicePort + AdminServicePort,
        N: NewsletterServicePort,
        P: PublisherServicePort,
    {
        web::scope("/api/v1")
            .app_data(subscription_service)
            .app_data(access_service)
            .app_data(newsletter_service)
            .app_data(publisher_service)
            .service(newsletters_api::NewslettersApiV1::routes::<S, N>())
            .service(subscriptions_api::SubscriptionsApiV1::routes::<S>())
            .service(auth_api::AuthApiV1::routes::<A>())
            .service(admin_api::AdminApiV1::routes::<A, N, S, P>())
            .service(publishers_api::PublishersApiV1::routes::<P>())
            .service(publisher_api::PublisherApiV1::routes::<A, N, P>())
    }
}
