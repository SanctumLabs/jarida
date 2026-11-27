use crate::domain::access::ports::dto::publisher::SignUp;
use crate::domain::access::values::{DisplayName, DisplayNameError};
use crate::domain::shared::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;
use thiserror::Error;

/// The body of a Publisher sign-up. There is no password: it is chosen at verification.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SignUpRequestDto {
    email: String,
    display_name: String,
}

#[derive(Debug, Clone, Error)]
pub enum ParseSignUpHttpRequestError {
    #[error(transparent)]
    Email(#[from] EmailAddressError),

    #[error(transparent)]
    DisplayName(#[from] DisplayNameError),
}

impl SignUpRequestDto {
    /// Converts the HTTP request body into a domain request.
    pub fn try_into_domain(&self) -> Result<SignUp, ParseSignUpHttpRequestError> {
        Ok(SignUp {
            email: EmailAddress::new(&self.email)?,
            display_name: DisplayName::new(&self.display_name)?,
        })
    }
}
