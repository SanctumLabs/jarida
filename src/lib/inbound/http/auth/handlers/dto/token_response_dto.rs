use crate::domain::access::ports::dto::login_request::IssuedTokens;
use serde::Serialize;
use std::fmt::{Debug, Formatter};

/// The tokens a login or a refresh hands out. The fields are returned inside the standard
/// `data` envelope, like every other response.
///
/// Holds the tokens as plain strings, for serialization only.
#[derive(PartialEq, Eq, Serialize)]
pub struct TokenResponseDto {
    access_token: String,
    token_type: &'static str,
    expires_in: u64,
    refresh_token: String,
}

/// Redacted: this holds a live login.
impl Debug for TokenResponseDto {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponseDto")
            .field("expires_in", &self.expires_in)
            .finish_non_exhaustive()
    }
}

impl From<&IssuedTokens> for TokenResponseDto {
    fn from(tokens: &IssuedTokens) -> Self {
        Self {
            access_token: tokens.access.token.as_ref().to_string(),
            token_type: "Bearer",
            expires_in: tokens.access.expires_in_seconds,
            refresh_token: tokens.refresh.as_ref().to_string(),
        }
    }
}
