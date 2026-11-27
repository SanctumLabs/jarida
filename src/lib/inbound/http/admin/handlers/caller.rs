//! Which Account an `{id}` in an admin path names. Who is calling is the admin scope's guard's
//! business ([`Caller`](crate::inbound::http::auth::guard::Caller)).

use crate::domain::shared::ids::AccountId;
use crate::inbound::http::responses::api_error::ApiError;
use uuid::Uuid;

/// The Account Id in a path. A malformed one names no Account, so it is a `404`.
pub fn account_id(raw: &str) -> Result<AccountId, ApiError> {
    Uuid::parse_str(raw)
        .map(AccountId::from)
        .map_err(|_| ApiError::NotFound("account not found".to_string()))
}
