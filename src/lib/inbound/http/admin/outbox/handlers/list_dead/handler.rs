use crate::domain::outbox::ports::dead_messages::DeadMessageServicePort;
use crate::inbound::http::admin::outbox::handlers::list_dead::list_dead_dto::{
    DeadMessageResponseDto, ListDeadRequestDto,
};
use crate::inbound::http::auth::guard::Caller;
use crate::inbound::http::responses::api_error::ApiError;
use crate::inbound::http::responses::api_success::ApiSuccess;
use actix_web::http::StatusCode;
use actix_web::web;

/// The messages that ended Dead and are still kept, newest first.
#[tracing::instrument(name = "List dead outbox messages request", skip_all)]
pub async fn list_dead<D: DeadMessageServicePort>(
    _: Caller,
    query: web::Query<ListDeadRequestDto>,
    dead_messages: web::Data<D>,
) -> Result<ApiSuccess<Vec<DeadMessageResponseDto>>, ApiError> {
    let (filter, before, limit) = query.try_into_domain()?;
    let messages = dead_messages.list_dead(&filter, before, limit).await?;

    Ok(ApiSuccess::new(
        StatusCode::OK,
        messages.iter().map(DeadMessageResponseDto::from).collect(),
    ))
}
