pub(crate) mod dto;
pub mod get_newsletter;
pub mod list_newsletters;
pub mod subscribe;

use crate::domain::newsletter::entities::id::NewsletterId;
use crate::inbound::http::responses::api_error::ApiError;
use uuid::Uuid;

/// The answer for a Newsletter the public cannot see: a Draft, a Deleted, an unknown or a
/// malformed one all look the same.
pub(crate) fn newsletter_not_found() -> ApiError {
    ApiError::NotFound("newsletter not found".to_string())
}

/// The Newsletter Id in a path. A malformed one names no Newsletter, so it is a `404`, worded as
/// for an unavailable one.
pub(crate) fn newsletter_id(raw: &str) -> Result<NewsletterId, ApiError> {
    Uuid::parse_str(raw)
        .map(NewsletterId::from)
        .map_err(|_| newsletter_not_found())
}
