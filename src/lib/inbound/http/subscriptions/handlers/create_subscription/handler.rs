use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::service::SubscriptionService;
use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_dto::CreateSubscriptionRequestDto;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use actix_web::{HttpResponse, web};
use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_response_dto::CreateSubscriptionResponseDto;

pub async fn subscribe(
    request: web::Json<CreateSubscriptionRequestDto>,
    subscription_service: web::Data<SubscriptionService<SubscriptionDatastore>>,
) -> HttpResponse {
    let domain_req = request.try_into_domain().unwrap();
    let created_subscription = subscription_service
        .create_subscription(&domain_req)
        .await
        .unwrap();
    let response = CreateSubscriptionResponseDto::from(&created_subscription);

    HttpResponse::Ok().json(response)
}
