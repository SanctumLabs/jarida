use crate::domain::access::ports::admin_service::AdminServicePort;
use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::publisher_service::PublisherServicePort;
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use crate::inbound::http::admin::admin_api;
use crate::inbound::http::auth::auth_api;
use crate::inbound::http::newsletters::newsletters_api;
use crate::inbound::http::publisher::publisher_api;
use crate::inbound::http::publishers::pending_sign_ups::PendingSignUps;
use crate::inbound::http::publishers::publishers_api;
use crate::inbound::http::publishers::sign_up_ip_limit::SignUpIpLimit;
use crate::inbound::http::subscriptions::subscriptions_api;
use actix_web::{Scope, web};

pub struct ApiV1;

impl ApiV1 {
    /// The `/api/v1` scope, with the services its handlers depend on registered as app data.
    ///
    /// Registration and routes share the type parameters `S`, `A`, `N`, `P`, `I` and `D`, so every
    /// `web::Data` a handler extracts is guaranteed to be registered. `pending_sign_ups` caps
    /// the detached sign-ups and resends, and `sign_up_ip_limit` the sign-ups and resends per
    /// client IP; they are not generic, and are registered here beside the services for the same
    /// reason.
    #[allow(clippy::too_many_arguments)] // One per service, each registered under its own type.
    pub fn scope<S, A, N, P, I, D>(
        subscription_service: web::Data<S>,
        access_service: web::Data<A>,
        newsletter_service: web::Data<N>,
        publisher_service: web::Data<P>,
        issue_service: web::Data<I>,
        dead_message_service: web::Data<D>,
        pending_sign_ups: web::Data<PendingSignUps>,
        sign_up_ip_limit: web::Data<SignUpIpLimit>,
    ) -> Scope
    where
        S: SubscriptionServicePort,
        A: AuthenticationServicePort + AdminServicePort,
        N: NewsletterServicePort,
        P: PublisherServicePort,
        I: IssueServicePort,
        D: DeadMessageServicePort,
    {
        web::scope("/api/v1")
            .app_data(subscription_service)
            .app_data(access_service)
            .app_data(newsletter_service)
            .app_data(publisher_service)
            .app_data(issue_service)
            .app_data(dead_message_service)
            .app_data(pending_sign_ups)
            .app_data(sign_up_ip_limit)
            .service(newsletters_api::NewslettersApiV1::routes::<S, N>())
            .service(subscriptions_api::SubscriptionsApiV1::routes::<S>())
            .service(auth_api::AuthApiV1::routes::<A>())
            .service(admin_api::AdminApiV1::routes::<A, N, S, P, I, D>())
            .service(publishers_api::PublishersApiV1::routes::<P>())
            .service(publisher_api::PublisherApiV1::routes::<A, N, P, I>())
    }
}
