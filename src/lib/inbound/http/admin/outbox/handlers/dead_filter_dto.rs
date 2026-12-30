//! The filter a listing and a re-drive share.

use crate::domain::outbox::values::outbox_kind::OutboxKind;
use crate::domain::outbox::values::redrive::{DeadFilter, DeadFilterError, RedriveTargetError};
use crate::inbound::http::responses::api_error::ApiError;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseDeadMessagesHttpRequestError {
    #[error("{0} is not an outbox message kind")]
    Kind(String),

    #[error("{0} is not a valid id")]
    Id(String),

    #[error("name ids, or a kind or issue_id, but not both")]
    IdsAndFilter,

    #[error("limit must be between 1 and {0}")]
    Limit(u32),

    #[error(transparent)]
    Filter(#[from] DeadFilterError),

    #[error(transparent)]
    Target(#[from] RedriveTargetError),
}

impl From<ParseDeadMessagesHttpRequestError> for ApiError {
    fn from(e: ParseDeadMessagesHttpRequestError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

pub fn parse_id(raw: &str) -> Result<Uuid, ParseDeadMessagesHttpRequestError> {
    Uuid::parse_str(raw).map_err(|_| ParseDeadMessagesHttpRequestError::Id(raw.to_string()))
}

pub fn parse_filter(
    kind: Option<&str>,
    issue_id: Option<&str>,
) -> Result<DeadFilter, ParseDeadMessagesHttpRequestError> {
    let kind = kind
        .map(|raw| {
            OutboxKind::parse(raw)
                .ok_or_else(|| ParseDeadMessagesHttpRequestError::Kind(raw.to_string()))
        })
        .transpose()?;
    Ok(DeadFilter::new(kind, issue_id.map(parse_id).transpose()?)?)
}
