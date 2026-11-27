use crate::domain::access::values::{ReviewStatus, ReviewStatusError};
use crate::domain::newsletter::ports::dto::newsletter::{Page, PageError};
use serde::Deserialize;
use thiserror::Error;

const DEFAULT_PER_PAGE: u32 = 20;

/// The query of the review list: `?status=&page=&per_page=`, all optional. Without a status it is
/// the review queue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReviewQueueRequestDto {
    status: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

impl ReviewQueueRequestDto {
    /// The Review Status to list, if one was asked for, and the [`Page`]: the first, of 20,
    /// unless it says otherwise.
    pub fn try_into_domain(
        &self,
    ) -> Result<(Option<ReviewStatus>, Page), ParseReviewQueueHttpRequestError> {
        let status = self
            .status
            .as_deref()
            .map(ReviewStatus::try_from)
            .transpose()?;
        let page = Page::new(
            self.page.unwrap_or(1),
            self.per_page.unwrap_or(DEFAULT_PER_PAGE),
        )?;
        Ok((status, page))
    }
}

#[derive(Debug, Clone, Error)]
pub enum ParseReviewQueueHttpRequestError {
    #[error(transparent)]
    Status(#[from] ReviewStatusError),

    #[error(transparent)]
    Page(#[from] PageError),
}
