use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_dto::CreateSubscriptionRequestDto;
use actix_web::{HttpResponse, web};

pub async fn subscribe(request: web::Json<CreateSubscriptionRequestDto>) -> HttpResponse {
    HttpResponse::Ok().finish()
}
