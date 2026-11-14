use crate::domain::access::ports::dto::accept_invite_request::AcceptInviteRequest;
use crate::domain::access::values::{InviteToken, OpaqueTokenError, Password, PasswordError};
use serde::Deserialize;
use thiserror::Error;

/// The body of an invite acceptance. Deliberately not `Debug`: it holds a token and a password.
#[derive(Deserialize)]
pub struct AcceptInviteRequestDto {
    token: String,
    password: String,
}

impl AcceptInviteRequestDto {
    /// Converts the HTTP request body into a domain request.
    pub fn try_into_domain(
        &self,
    ) -> Result<AcceptInviteRequest, ParseAcceptInviteHttpRequestError> {
        let token = InviteToken::new(&self.token)?;
        let password = Password::new(&self.password)?;
        Ok(AcceptInviteRequest::new(token, password))
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseAcceptInviteHttpRequestError {
    /// A malformed token cannot be a live Invite, so it is answered like an unknown one.
    #[error(transparent)]
    Token(#[from] OpaqueTokenError),

    #[error(transparent)]
    Password(#[from] PasswordError),
}
