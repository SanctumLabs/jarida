use actix_web::{Scope};
use actix_web::web::{scope, post};
use crate::inbound::http::subscriptions::handlers::create_subscription::handler::subscribe;

pub struct SubscriptionsApiV1;

impl SubscriptionsApiV1 {
    pub fn routes() -> Scope {
        scope("subscriptions")
            .route("", post().to(subscribe))
    }
}
