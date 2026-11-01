use crate::domain::newsletter::ports::dto::create_subscription_request::CreateSubscriptionError;
use crate::domain::newsletter::ports::subscription_service::SubscriptionServicePort;
use crate::domain::newsletter::service::SubscriptionService;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_dto::{
    CreateSubscriptionRequestDto, ParseCreateSubscriptionHttpRequestError,
};
use crate::inbound::http::subscriptions::handlers::create_subscription::create_subscription_response_dto::CreateSubscriptionResponseDto;
use crate::outbound::datastore::subscription_datastore::SubscriptionDatastore;
use actix_web::http::StatusCode;
use actix_web::web;

impl From<ParseCreateSubscriptionHttpRequestError> for ApiError {
    fn from(e: ParseCreateSubscriptionHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<CreateSubscriptionError> for ApiError {
    fn from(e: CreateSubscriptionError) -> Self {
        match e {
            CreateSubscriptionError::Duplicate { .. } => Self::Conflict(e.to_string()),
            CreateSubscriptionError::Unknown(cause) => cause.into(),
        }
    }
}

pub async fn subscribe(
    request: web::Json<CreateSubscriptionRequestDto>,
    subscription_service: web::Data<SubscriptionService<SubscriptionDatastore>>,
) -> Result<ApiSuccess<CreateSubscriptionResponseDto>, ApiError> {
    let domain_req = request.try_into_domain()?;
    let created_subscription = subscription_service
        .create_subscription(&domain_req)
        .await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        CreateSubscriptionResponseDto::from(&created_subscription),
    ))
}
