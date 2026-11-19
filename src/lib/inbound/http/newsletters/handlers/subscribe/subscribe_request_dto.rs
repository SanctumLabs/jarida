use crate::domain::newsletter::entities::id::NewsletterId;
use crate::domain::newsletter::ports::dto::subscribe_request::SubscribeRequest;
use crate::domain::newsletter::values::email::{EmailAddress, EmailAddressError};
use crate::domain::newsletter::values::subscriber_name::{SubscriberName, SubscriberNameError};
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SubscribeRequestDto {
    name: String,
    email: String,
}

impl SubscribeRequestDto {
    /// Converts the HTTP request body into a domain request to Subscribe to `newsletter_id`.
    pub fn try_into_domain(
        &self,
        newsletter_id: NewsletterId,
    ) -> Result<SubscribeRequest, ParseSubscribeHttpRequestError> {
        let name = SubscriberName::new(&self.name)?;
        let email = EmailAddress::new(&self.email)?;
        Ok(SubscribeRequest::new(newsletter_id, name, email))
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseSubscribeHttpRequestError {
    #[error(transparent)]
    Name(#[from] SubscriberNameError),

    #[error(transparent)]
    EmailAddress(#[from] EmailAddressError),
}
