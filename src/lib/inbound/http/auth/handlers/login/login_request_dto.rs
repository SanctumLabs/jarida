use crate::domain::access::ports::dto::login_request::LoginRequest;
use crate::domain::access::values::{Password, PasswordError};
use crate::domain::shared::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;
use thiserror::Error;

/// The body of a login. Deliberately not `Debug`: it holds a password.
#[derive(Deserialize)]
pub struct LoginRequestDto {
    email: String,
    password: String,
}

impl LoginRequestDto {
    /// Converts the HTTP request body into a domain request.
    pub fn try_into_domain(&self) -> Result<LoginRequest, ParseLoginHttpRequestError> {
        let email = EmailAddress::new(&self.email)?;
        let password = Password::new(&self.password)?;
        Ok(LoginRequest::new(email, password))
    }
}

/// Why a login body could not be parsed. The handler answers all of them as a failed login, so
/// a client cannot tell a malformed email from an unknown one.
#[derive(Debug, Clone, Error)]
pub enum ParseLoginHttpRequestError {
    #[error(transparent)]
    EmailAddress(#[from] EmailAddressError),

    #[error(transparent)]
    Password(#[from] PasswordError),
}
