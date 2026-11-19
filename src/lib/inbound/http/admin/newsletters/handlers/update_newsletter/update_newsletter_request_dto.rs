use crate::domain::newsletter::ports::dto::newsletter::UpdateNewsletter;
use crate::domain::newsletter::values::description::{Description, DescriptionError};
use crate::domain::newsletter::values::newsletter_name::{NewsletterName, NewsletterNameError};
use serde::Deserialize;
use thiserror::Error;

/// The body of a change to a Newsletter: each field present replaces the current value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateNewsletterRequestDto {
    name: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseUpdateNewsletterHttpRequestError {
    #[error(transparent)]
    Name(#[from] NewsletterNameError),

    #[error(transparent)]
    Description(#[from] DescriptionError),
}

impl UpdateNewsletterRequestDto {
    pub fn try_into_domain(
        &self,
    ) -> Result<UpdateNewsletter, ParseUpdateNewsletterHttpRequestError> {
        Ok(UpdateNewsletter {
            name: self.name.as_deref().map(NewsletterName::new).transpose()?,
            description: self
                .description
                .as_deref()
                .map(Description::new)
                .transpose()?,
        })
    }
}
