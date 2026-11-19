use crate::domain::newsletter::ports::dto::newsletter::CreateNewsletter;
use crate::domain::newsletter::values::description::{Description, DescriptionError};
use crate::domain::newsletter::values::newsletter_name::{NewsletterName, NewsletterNameError};
use serde::Deserialize;
use thiserror::Error;

/// The body of a Newsletter to create.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CreateNewsletterRequestDto {
    name: String,
    description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseCreateNewsletterHttpRequestError {
    #[error(transparent)]
    Name(#[from] NewsletterNameError),

    #[error(transparent)]
    Description(#[from] DescriptionError),
}

impl CreateNewsletterRequestDto {
    pub fn try_into_domain(
        &self,
    ) -> Result<CreateNewsletter, ParseCreateNewsletterHttpRequestError> {
        Ok(CreateNewsletter {
            name: NewsletterName::new(&self.name)?,
            description: Description::new(&self.description)?,
        })
    }
}
