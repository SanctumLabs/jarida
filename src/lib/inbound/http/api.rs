use crate::inbound::http::subscriptions::subscriptions_api;
use actix_web::{Scope, web};

pub struct ApiV1;

impl ApiV1 {
    pub fn routes() -> Scope {
        web::scope("/api/v1").service(subscriptions_api::SubscriptionsApiV1::routes())
    }
}
