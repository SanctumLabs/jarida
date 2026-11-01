use crate::domain::newsletter::ports::dto::confirm_request::ConfirmRequest;
use crate::domain::newsletter::values::confirmation_token::{
    ConfirmationToken, ConfirmationTokenError,
};
use serde::Deserialize;
use thiserror::Error;

/// The query string of a confirmation link: `?token=...`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConfirmRequestDto {
    token: String,
}

impl ConfirmRequestDto {
    /// Converts the HTTP query into a domain request.
    pub fn try_into_domain(&self) -> Result<ConfirmRequest, ParseConfirmHttpRequestError> {
        let token = ConfirmationToken::new(&self.token)?;
        Ok(ConfirmRequest::new(token))
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseConfirmHttpRequestError {
    #[error(transparent)]
    Token(#[from] ConfirmationTokenError),
}
