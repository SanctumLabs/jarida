use super::single_line_text::{SingleLineTextError, parse_single_line};
use crate::domain::newsletter::values::safe_string::SafeString;
use std::fmt::{Display, Formatter};
use thiserror::Error;

const MAX_CHARACTERS: usize = 100;

/// The Publisher's legal name, which an Admin checks at review. Personal data: it is never put in an Audit Event.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LegalName(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("legal name {0}")]
pub struct LegalNameError(#[from] pub SingleLineTextError);

impl LegalName {
    /// Surrounding whitespace is dropped; what remains must be 1 to 100 characters, follow the
    /// `SafeString` character rules and contain no control character.
    pub fn new(raw: &str) -> Result<Self, LegalNameError> {
        Ok(Self(parse_single_line(raw, MAX_CHARACTERS)?))
    }
}

impl AsRef<str> for LegalName {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

impl Display for LegalName {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::{LegalName, LegalNameError};
    use crate::domain::access::values::single_line_text::SingleLineTextError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn the_limit_is_allowed() {
        assert_ok!(LegalName::new(&"a".repeat(100)));
    }

    #[test]
    fn one_over_the_limit_is_refused() {
        assert_err_eq!(
            LegalName::new(&"a".repeat(100 + 1)),
            LegalNameError(SingleLineTextError::TooLong { max: 100 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            LegalName::new("  "),
            LegalNameError(SingleLineTextError::Empty)
        );
    }

    #[test]
    fn a_line_break_is_refused() {
        assert_err_eq!(
            LegalName::new("Ada\nLovelace"),
            LegalNameError(SingleLineTextError::ControlCharacter)
        );
    }

    #[test]
    fn surrounding_whitespace_is_dropped() {
        assert_eq!(
            LegalName::new("  Ada Lovelace ").unwrap().as_ref(),
            "Ada Lovelace"
        );
    }
}
