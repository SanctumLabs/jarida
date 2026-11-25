use std::fmt::{Display, Formatter};
use thiserror::Error;

/// Where a Newsletter is in its life. Whether a Deleted Newsletter can still be restored depends
/// on its Restore Window, not on its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NewsletterStatus {
    /// Created and being prepared; invisible to the public.
    Draft,
    /// Listed publicly and open to Subscribes.
    Published,
    /// Taken down from Published: invisible to the public and open to no new Subscribes, with its
    /// Subscribers kept. It can be Published again.
    Unpublished,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0} is not a newsletter status")]
pub struct NewsletterStatusError(String);

impl NewsletterStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            NewsletterStatus::Draft => "draft",
            NewsletterStatus::Published => "published",
            NewsletterStatus::Unpublished => "unpublished",
            NewsletterStatus::Deleted => "deleted",
        }
    }
}

impl TryFrom<&str> for NewsletterStatus {
    type Error = NewsletterStatusError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "draft" => Ok(Self::Draft),
            "published" => Ok(Self::Published),
            "unpublished" => Ok(Self::Unpublished),
            "deleted" => Ok(Self::Deleted),
            other => Err(NewsletterStatusError(other.to_string())),
        }
    }
}

impl Display for NewsletterStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::NewsletterStatus;
    use claims::assert_err;

    #[test]
    fn round_trips_through_its_string_form() {
        for status in [
            NewsletterStatus::Draft,
            NewsletterStatus::Published,
            NewsletterStatus::Unpublished,
            NewsletterStatus::Deleted,
        ] {
            assert_eq!(NewsletterStatus::try_from(status.as_str()).unwrap(), status);
        }
    }

    #[test]
    fn unpublished_is_stored_as_unpublished() {
        assert_eq!(NewsletterStatus::Unpublished.as_str(), "unpublished");
    }

    #[test]
    fn purged_is_not_a_domain_status() {
        assert_err!(NewsletterStatus::try_from("purged"));
        assert_err!(NewsletterStatus::try_from("Draft"));
    }
}
