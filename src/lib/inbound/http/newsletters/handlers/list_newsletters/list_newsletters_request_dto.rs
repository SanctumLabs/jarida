use crate::domain::newsletter::ports::dto::newsletter::{Page, PageError};
use serde::Deserialize;
use thiserror::Error;

const DEFAULT_PER_PAGE: u32 = 20;

/// The query of the public list: `?page=&per_page=`, both optional.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ListNewslettersRequestDto {
    page: Option<u32>,
    per_page: Option<u32>,
}

impl ListNewslettersRequestDto {
    /// Converts the query into the [`Page`] asked for: the first, of 20, unless it says otherwise.
    pub fn try_into_domain(&self) -> Result<Page, ParseListNewslettersHttpRequestError> {
        Ok(Page::new(
            self.page.unwrap_or(1),
            self.per_page.unwrap_or(DEFAULT_PER_PAGE),
        )?)
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseListNewslettersHttpRequestError {
    #[error(transparent)]
    Page(#[from] PageError),
}
