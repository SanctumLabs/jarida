use crate::inbound::http::subscriptions::handlers::create_subscription::handler::subscribe;
use actix_web::Scope;
use actix_web::web::{post, scope};

pub struct SubscriptionsApiV1;

impl SubscriptionsApiV1 {
    pub fn routes() -> Scope {
        scope("subscriptions").route("", post().to(subscribe))
    }
}
