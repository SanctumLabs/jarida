use crate::domain::newsletter::values::description::Description;
use crate::domain::newsletter::values::newsletter_name::NewsletterName;
use thiserror::Error;

/// A request to create a Newsletter, which starts as a Draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateNewsletter {
    pub name: NewsletterName,
    pub description: Description,
}

/// A request to change a Newsletter: each field present replaces the current value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateNewsletter {
    pub name: Option<NewsletterName>,
    pub description: Option<Description>,
}

const MAX_PER_PAGE: u32 = 100;

/// Which slice of a list to return: `per_page` items, starting after `number - 1` earlier pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    number: u32,
    per_page: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PageError {
    #[error("page number must be at least 1")]
    NumberTooSmall,

    #[error("items per page must be between 1 and {MAX_PER_PAGE}")]
    PerPageOutOfRange,
}

impl Page {
    /// `number` counts from 1; `per_page` is 1 to 100.
    pub fn new(number: u32, per_page: u32) -> Result<Self, PageError> {
        if number == 0 {
            return Err(PageError::NumberTooSmall);
        }
        if !(1..=MAX_PER_PAGE).contains(&per_page) {
            return Err(PageError::PerPageOutOfRange);
        }
        Ok(Self { number, per_page })
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    pub fn per_page(&self) -> u32 {
        self.per_page
    }

    /// How many items come before this page.
    pub fn offset(&self) -> u64 {
        u64::from(self.number - 1) * u64::from(self.per_page)
    }
}

#[derive(Debug, Error)]
pub enum CreateNewsletterError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// The caller is an unreviewed Publisher who already owns as many Newsletters as one may.
    #[error("your publisher profile must be reviewed before you can create more newsletters")]
    LimitReached,

    /// Another Newsletter that is not Permanently Deleted has this Newsletter Name, ignoring
    /// letter case.
    #[error("a newsletter with this name already exists")]
    NameTaken,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum UpdateNewsletterError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    #[error("no such newsletter")]
    NotFound,

    #[error("a newsletter with this name already exists")]
    NameTaken,

    #[error("the newsletter is deleted")]
    Deleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum PublishNewsletterError {
    /// The caller is a Publisher whose Review Status does not allow it (Publishing rights).
    #[error("your publisher profile must be verified first")]
    Forbidden,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is deleted")]
    Deleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum UnpublishError {
    #[error("no such newsletter")]
    NotFound,

    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known),
    /// or whose standing changed while unpublishing. Any other Publisher may Unpublish their own
    /// Newsletters, Verified or not.
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// The Newsletter is a Draft or Deleted, so there is nothing to take down.
    #[error("the newsletter is not published")]
    NotPublished,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum DeleteNewsletterError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is already deleted")]
    AlreadyDeleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RestoreNewsletterError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// The Newsletter would go live again and the caller is a Publisher who may not Publish, or
    /// whose standing changed while restoring.
    #[error("your publisher profile must be verified first")]
    NotVerified,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is not deleted")]
    NotDeleted,

    #[error("the newsletter is permanently deleted")]
    PermanentlyDeleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ListNewslettersError {
    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum GetNewsletterError {
    #[error("no such newsletter")]
    NotFound,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ImageUploadError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// The caller is an unreviewed Publisher, who may write but not upload images.
    #[error("your publisher profile must be reviewed before you can upload images")]
    NotReviewed,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is deleted")]
    Deleted,

    /// The declared size is over what the kind of image allows.
    #[error("the image is larger than its kind allows")]
    TooLarge,

    #[error("an image must not be empty")]
    Empty,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum ConfirmImageError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    /// The caller is an unreviewed Publisher, who may write but not upload images.
    #[error("your publisher profile must be reviewed before you can upload images")]
    NotReviewed,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is deleted")]
    Deleted,

    /// The key is not an unexpired upload that was started for this image.
    #[error("the upload is not pending")]
    NotPending,

    /// What was uploaded is not an acceptable image; the reason is for the client.
    #[error("{0}")]
    Invalid(String),

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[derive(Debug, Error)]
pub enum RemoveImageError {
    /// The caller is a Publisher whose Review Status allows no changes (Suspended, or not known).
    #[error("your publisher profile does not allow changes")]
    Forbidden,

    #[error("no such newsletter")]
    NotFound,

    #[error("the newsletter is deleted")]
    Deleted,

    #[error(transparent)]
    Unknown(#[from] anyhow::Error),
}

#[cfg(test)]
mod tests {
    use super::{Page, PageError};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn pages_count_from_one_and_hold_up_to_a_hundred_items() {
        assert_ok!(Page::new(1, 1));
        assert_ok!(Page::new(7, 100));
        assert_err_eq!(Page::new(0, 10), PageError::NumberTooSmall);
        assert_err_eq!(Page::new(1, 0), PageError::PerPageOutOfRange);
        assert_err_eq!(Page::new(1, 101), PageError::PerPageOutOfRange);
    }

    #[test]
    fn a_page_starts_after_the_earlier_pages() {
        assert_eq!(Page::new(1, 20).unwrap().offset(), 0);
        assert_eq!(Page::new(3, 20).unwrap().offset(), 40);
    }
}
