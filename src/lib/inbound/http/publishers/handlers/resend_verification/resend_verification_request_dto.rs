use crate::domain::shared::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;

/// The body of a request for a fresh verification link.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResendVerificationRequestDto {
    email: String,
}

impl ResendVerificationRequestDto {
    /// Converts the HTTP request body into the domain's Email Address.
    pub fn try_into_domain(&self) -> Result<EmailAddress, EmailAddressError> {
        EmailAddress::new(&self.email)
    }
}
