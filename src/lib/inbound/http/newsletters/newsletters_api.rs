use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::newsletters::handlers::subscribe::handler::subscribe;
use actix_web::Scope;
use actix_web::web::{post, scope};

pub struct NewslettersApiV1;

impl NewslettersApiV1 {
    /// Public routes for Newsletters. Handlers extract `web::Data<S>`, which [`ApiV1::scope`]
    /// registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<S: SubscriptionServicePort>() -> Scope {
        scope("newsletters").route("/{id}/subscriptions", post().to(subscribe::<S>))
    }
}
