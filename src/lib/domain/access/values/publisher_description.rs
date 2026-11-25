use super::single_line_text::{SingleLineTextError, parse_text};
use thiserror::Error;

const MAX_CHARACTERS: usize = 2000;

/// What a Publisher will publish, as shown to the Admin who reviews them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublisherDescription(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("description {0}")]
pub struct PublisherDescriptionError(#[from] pub SingleLineTextError);

impl PublisherDescription {
    /// Surrounding whitespace is dropped; what remains must be 1 to 2 000 characters with no `<`
    /// or `>`. Line breaks (`\n`) are allowed; other control characters are not.
    pub fn new(raw: &str) -> Result<Self, PublisherDescriptionError> {
        Ok(Self(parse_text(raw, MAX_CHARACTERS, true)?))
    }
}

impl AsRef<str> for PublisherDescription {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{PublisherDescription, PublisherDescriptionError};
    use crate::domain::access::values::single_line_text::SingleLineTextError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn two_thousand_characters_is_allowed() {
        assert_ok!(PublisherDescription::new(&"a".repeat(2000)));
    }

    #[test]
    fn two_thousand_and_one_is_refused() {
        assert_err_eq!(
            PublisherDescription::new(&"a".repeat(2001)),
            PublisherDescriptionError(SingleLineTextError::TooLong { max: 2000 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            PublisherDescription::new(" \n "),
            PublisherDescriptionError(SingleLineTextError::Empty)
        );
    }

    #[test]
    fn urls_and_brackets_are_allowed() {
        assert_ok!(PublisherDescription::new(
            "See https://x.y/z (see) [here] \"now\""
        ));
    }

    #[test]
    fn other_control_characters_are_refused() {
        assert_err_eq!(
            PublisherDescription::new("a\tb"),
            PublisherDescriptionError(SingleLineTextError::ControlCharacter)
        );
        assert_err_eq!(
            PublisherDescription::new("a\r\nb"),
            PublisherDescriptionError(SingleLineTextError::ControlCharacter)
        );
    }

    #[test]
    fn line_breaks_inside_are_allowed() {
        assert_ok!(PublisherDescription::new("Line one.\nLine two."));
    }
}
