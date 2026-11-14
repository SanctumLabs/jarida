use crate::domain::access::entities::id::SessionId;
use crate::domain::access::values::IssuedAccessToken;
use crate::domain::shared::ids::AccountId;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// What a valid Access Token says: whose it is and which Session it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessClaims {
    pub account_id: AccountId,
    pub session_id: SessionId,
}

/// The Access Token is malformed, forged or expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid access token")]
pub struct InvalidAccessToken;

/// `AccessTokensPort` issues and verifies Access Tokens.
///
/// External modules must conform to this contract – the domain is not concerned with the
/// implementation details or underlying technology of any external code.
pub trait AccessTokensPort: Send + Sync + Clone + 'static {
    /// Issue an Access Token for `account_id` in `session_id`, valid from `now`.
    fn issue(
        &self,
        account_id: &AccountId,
        session_id: &SessionId,
        now: DateTime<Utc>,
    ) -> Result<IssuedAccessToken, anyhow::Error>;

    /// Check `token` as of `now`.
    ///
    /// # Errors
    ///
    /// - [InvalidAccessToken] if it is malformed, forged or expired.
    fn verify(&self, token: &str, now: DateTime<Utc>) -> Result<AccessClaims, InvalidAccessToken>;
}
