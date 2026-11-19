use thiserror::Error;
use unicode_segmentation::UnicodeSegmentation;

const MAX_GRAPHEMES: usize = 256;
const FORBIDDEN_CHARACTERS: [char; 11] = ['[', ']', '/', '(', ')', '"', '<', '>', '\\', '{', '}'];

/// A validated, non-empty, and sanitized string wrapper.
///
/// `SafeString` ensures that the contained data is suitable for display and storage
/// by enforcing length limits and prohibiting characters commonly used in
/// injection attacks or formatting exploits.
///
/// ### Constraints
/// 1. **Non-Empty**: Cannot be empty or consist solely of whitespace.
/// 2. **Length**: Must be 256 graphemes or fewer (Unicode-aware).
/// 3. **Sanitized**: Cannot contain specific forbidden symbols: `[ ] / ( ) " < > \ { }`.
///
/// ### Use Case
/// Use this type for any user-provided text that needs to be displayed in the UI
/// or passed through the system without risking basic injection or layout breakage.
#[derive(Debug, Clone, Hash, Eq, PartialEq, PartialOrd, Ord)]
pub struct SafeString(String);

/// The reason a string was rejected by [`SafeString::parse`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SafeStringError {
    #[error("must not be empty")]
    Empty,

    #[error("must be at most {max} characters long")]
    TooLong { max: usize },

    #[error("must not contain '{0}'")]
    ForbiddenCharacter(char),
}

impl SafeString {
    /// Parses and validates a raw string into a `SafeString`.
    ///
    /// This is the only way to create a `SafeString`, ensuring the "Always-Valid"
    /// property of the domain model.
    ///
    /// ### Errors
    /// Returns the first [`SafeStringError`] found, checked in this order: empty, too long,
    /// forbidden character.
    pub fn parse(s: String) -> Result<SafeString, SafeStringError> {
        Self::parse_up_to(s, MAX_GRAPHEMES)
    }

    /// Like [`SafeString::parse`], with a length limit of `max` graphemes instead of 256.
    pub fn parse_up_to(s: String, max: usize) -> Result<SafeString, SafeStringError> {
        if s.trim().is_empty() {
            return Err(SafeStringError::Empty);
        }

        if s.graphemes(true).count() > max {
            return Err(SafeStringError::TooLong { max });
        }

        if let Some(forbidden) = s.chars().find(|c| FORBIDDEN_CHARACTERS.contains(c)) {
            return Err(SafeStringError::ForbiddenCharacter(forbidden));
        }

        Ok(Self(s))
    }
}

impl AsRef<str> for SafeString {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{SafeString, SafeStringError};
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn a_grapheme_long_name_is_valid() {
        let name = "ë".repeat(256);
        assert_ok!(SafeString::parse(name));
    }

    #[test]
    fn a_name_longer_than_256_graphemes_is_rejected() {
        let name = "a".repeat(257);
        assert_err_eq!(
            SafeString::parse(name),
            SafeStringError::TooLong { max: 256 }
        );
    }

    #[test]
    fn whitespace_only_names_are_rejected() {
        assert_err_eq!(SafeString::parse(" ".to_string()), SafeStringError::Empty);
    }

    #[test]
    fn empty_string_is_rejected() {
        assert_err_eq!(SafeString::parse("".to_string()), SafeStringError::Empty);
    }

    #[test]
    fn names_containing_an_invalid_character_are_rejected() {
        for forbidden in ['[', ']', '/', '(', ')', '"', '<', '>', '\\', '{', '}'] {
            let name = format!("Ursula {forbidden}");
            assert_err_eq!(
                SafeString::parse(name),
                SafeStringError::ForbiddenCharacter(forbidden)
            );
        }
    }

    #[test]
    fn a_valid_name_is_parsed_successfully() {
        let name = "John Doe".to_string();
        assert_ok!(SafeString::parse(name));
    }
}
