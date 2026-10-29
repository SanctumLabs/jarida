use crate::domain::newsletter::entities::subscription_name::{
    SubscriptionName, SubscriptionNameError,
};
use crate::domain::newsletter::ports::dto::create_subscription_request::CreateSubscriptionRequest;
use crate::domain::newsletter::values::email::{EmailAddress, EmailAddressError};
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateSubscriptionRequestDto {
    name: String,
    email: String,
}

impl CreateSubscriptionRequestDto {
    /// Converts the HTTP request body into a domain request.
    pub fn try_into_domain(
        &self,
    ) -> Result<CreateSubscriptionRequest, ParseCreateSubscriptionHttpRequestError> {
        let name = SubscriptionName::new(&self.name)?;
        let email = EmailAddress::new(&self.email)?;
        Ok(CreateSubscriptionRequest::new(name, email))
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseCreateSubscriptionHttpRequestError {
    #[error(transparent)]
    Name(#[from] SubscriptionNameError),

    #[error(transparent)]
    EmailAddress(#[from] EmailAddressError),
}
