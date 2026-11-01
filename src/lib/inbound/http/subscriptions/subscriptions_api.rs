use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::inbound::http::subscriptions::handlers::confirm::handler::confirm;
use crate::inbound::http::subscriptions::handlers::subscribe::handler::subscribe;
use actix_web::Scope;
use actix_web::web::{get, post, scope};

pub struct SubscriptionsApiV1;

impl SubscriptionsApiV1 {
    /// Routes for Subscriptions. Handlers extract `web::Data<S>`, which [`ApiV1::scope`] registers.
    ///
    /// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
    pub fn routes<S: SubscriptionServicePort>() -> Scope {
        scope("subscriptions")
            .route("", post().to(subscribe::<S>))
            .route("/confirm", get().to(confirm::<S>))
    }
}
