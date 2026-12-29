//! A Newsletter's Issues, under `/newsletters/{id}/issues`. The admin and the Publisher scopes
//! both mount these routes beside the Newsletter routes, as they do those.

pub mod dto;
pub mod handlers;

use crate::domain::newsletter::entities::id::IssueId;
use crate::domain::newsletter::ports::issue_service::IssueServicePort;
use crate::inbound::http::responses::api_error::ApiError;
use actix_web::Scope;
use actix_web::web::{delete, get, patch, post};
use uuid::Uuid;

/// The Issue routes, added to a scope that holds the Newsletter routes.
pub(crate) fn issue_routes<I: IssueServicePort>(scope: Scope) -> Scope {
    scope
        .route("/{id}/issues", get().to(handlers::list_issues::<I>))
        .route("/{id}/issues", post().to(handlers::create_issue::<I>))
        .route(
            "/{id}/issues/{issue_id}",
            get().to(handlers::get_issue::<I>),
        )
        .route(
            "/{id}/issues/{issue_id}",
            patch().to(handlers::update_issue::<I>),
        )
        .route(
            "/{id}/issues/{issue_id}",
            delete().to(handlers::delete_issue::<I>),
        )
        .route(
            "/{id}/issues/{issue_id}/delivery",
            get().to(handlers::get_issue_delivery::<I>),
        )
        .route(
            "/{id}/issues/{issue_id}/send",
            post().to(handlers::send_issue::<I>),
        )
        .route(
            "/{id}/issues/{issue_id}/cancel",
            post().to(handlers::cancel_issue::<I>),
        )
}

/// The Issue Id in a path. A malformed one names no Issue, so it is a `404`.
pub(crate) fn issue_id(raw: &str) -> Result<IssueId, ApiError> {
    Uuid::parse_str(raw)
        .map(IssueId::from)
        .map_err(|_| ApiError::NotFound("no such issue".to_string()))
}
