use crate::domain::newsletter::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;
use thiserror::Error;

/// The body of an Admin Lookup: `{ "email": "..." }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LookupSubscriptionRequestDto {
    email: String,
}

#[derive(Debug, Clone, Error)]
pub enum ParseLookupSubscriptionHttpRequestError {
    #[error(transparent)]
    Email(#[from] EmailAddressError),
}

impl LookupSubscriptionRequestDto {
    pub fn try_into_domain(&self) -> Result<EmailAddress, ParseLookupSubscriptionHttpRequestError> {
        Ok(EmailAddress::new(&self.email)?)
    }
}
