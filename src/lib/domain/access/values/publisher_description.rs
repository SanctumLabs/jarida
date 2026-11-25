use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use thiserror::Error;

const MAX_CHARACTERS: usize = 2000;

/// What a Publisher will publish, as shown to the Admin who reviews them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublisherDescription(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("description {0}")]
pub struct PublisherDescriptionError(#[from] pub SafeStringError);

impl PublisherDescription {
    /// Surrounding whitespace is dropped; what remains must be 1 to 2 000 characters.
    pub fn new(raw: &str) -> Result<Self, PublisherDescriptionError> {
        Ok(Self(SafeString::parse_up_to(
            raw.trim().to_string(),
            MAX_CHARACTERS,
        )?))
    }
}

impl AsRef<str> for PublisherDescription {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{PublisherDescription, PublisherDescriptionError};
    use crate::domain::newsletter::values::safe_string::SafeStringError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn two_thousand_characters_is_allowed() {
        assert_ok!(PublisherDescription::new(&"a".repeat(2000)));
    }

    #[test]
    fn two_thousand_and_one_is_refused() {
        assert_err_eq!(
            PublisherDescription::new(&"a".repeat(2001)),
            PublisherDescriptionError(SafeStringError::TooLong { max: 2000 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            PublisherDescription::new(" \n "),
            PublisherDescriptionError(SafeStringError::Empty)
        );
    }

    #[test]
    fn line_breaks_inside_are_allowed() {
        assert_ok!(PublisherDescription::new("Line one.\nLine two."));
    }
}
