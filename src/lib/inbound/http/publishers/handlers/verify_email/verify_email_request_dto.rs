use crate::domain::access::values::{OpaqueTokenError, Password, PasswordError, VerificationToken};
use serde::Deserialize;
use thiserror::Error;

/// The body of an email verification: the token from the link, and the password the Publisher
/// chooses. Deliberately not `Debug`: it holds a token and a password.
#[derive(Deserialize)]
pub struct VerifyEmailRequestDto {
    token: String,
    password: String,
}

#[derive(Debug, Clone, Error)]
pub enum ParseVerifyEmailHttpRequestError {
    /// A malformed token cannot be a live one, so it is answered like an unknown one.
    #[error(transparent)]
    Token(#[from] OpaqueTokenError),

    /// Refused here, before the service, so the token is not used up by a password that breaks
    /// the rules.
    #[error(transparent)]
    Password(#[from] PasswordError),
}

impl VerifyEmailRequestDto {
    /// Converts the HTTP request body into the domain's token and password.
    pub fn try_into_domain(
        &self,
    ) -> Result<(VerificationToken, Password), ParseVerifyEmailHttpRequestError> {
        let token = VerificationToken::new(&self.token)?;
        let password = Password::new(&self.password)?;
        Ok((token, password))
    }
}
