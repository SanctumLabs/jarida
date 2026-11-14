//! What every admin handler does first: find out who is calling, and which Account an `{id}`
//! names.

use crate::domain::access::ports::authentication_service::AuthenticationServicePort;
use crate::domain::access::ports::dto::authenticated_account::AuthenticatedAccount;
use crate::domain::shared::ids::AccountId;
use crate::inbound::http::auth::bearer_token::BearerToken;
use crate::inbound::http::responses::api_error::ApiError;
use uuid::Uuid;

/// The Account behind the bearer token, or `401`.
pub async fn authenticate<A: AuthenticationServicePort>(
    service: &A,
    token: &BearerToken,
) -> Result<AuthenticatedAccount, ApiError> {
    Ok(service.authenticate(token.as_str()).await?)
}

/// The Account Id in a path. A malformed one names no Account, so it is a `404`.
pub fn account_id(raw: &str) -> Result<AccountId, ApiError> {
    Uuid::parse_str(raw)
        .map(AccountId::from)
        .map_err(|_| ApiError::NotFound("account not found".to_string()))
}
