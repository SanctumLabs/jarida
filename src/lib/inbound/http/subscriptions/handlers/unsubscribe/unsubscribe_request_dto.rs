use crate::domain::newsletter::values::unsubscribe_token::{
    UnsubscribeToken, UnsubscribeTokenError,
};
use serde::Deserialize;
use thiserror::Error;

/// The body of an Unsubscribe: `{ "token": "..." }`. Deliberately not `Debug`: the token lets its
/// holder Unsubscribe.
#[derive(Deserialize)]
pub struct UnsubscribeRequestDto {
    token: String,
}

impl UnsubscribeRequestDto {
    /// Parses the token. Its shape is the only thing checked here; the signature is the
    /// service's to verify.
    pub fn try_into_domain(&self) -> Result<UnsubscribeToken, ParseUnsubscribeHttpRequestError> {
        Ok(UnsubscribeToken::parse(&self.token)?)
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseUnsubscribeHttpRequestError {
    #[error(transparent)]
    Token(#[from] UnsubscribeTokenError),
}
