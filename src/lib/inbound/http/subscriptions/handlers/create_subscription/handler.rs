use actix_web::{web, HttpResponse};
use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_dto::CreateSubscriptionRequestDto;

pub async fn subscribe(request: web::Json<CreateSubscriptionRequestDto>) -> HttpResponse {
    HttpResponse::Ok().finish()
}
