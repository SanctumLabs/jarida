use crate::domain::newsletter::ports::newsletter_service::NewsletterServicePort;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::newsletters::handlers::get_newsletter::handler::get_newsletter;
use crate::inbound::http::newsletters::handlers::list_newsletters::handler::list_newsletters;
use crate::inbound::http::newsletters::handlers::subscribe::handler::subscribe;
use actix_web::Scope;
use actix_web::web::{get, post, scope};

pub struct NewslettersApiV1;

impl NewslettersApiV1 {
    /// Public routes for Newsletters. Handlers extract `web::Data<S>` and `web::Data<N>`, which
    /// [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<S: SubscriptionServicePort, N: NewsletterServicePort>() -> Scope {
        scope("newsletters")
            .route("", get().to(list_newsletters::<N>))
            .route("/{id}", get().to(get_newsletter::<N>))
            .route("/{id}/subscriptions", post().to(subscribe::<S>))
    }
}
