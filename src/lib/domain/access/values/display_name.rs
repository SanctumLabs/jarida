use super::single_line_text::{SingleLineTextError, parse_single_line};
use std::fmt::{Display, Formatter};
use thiserror::Error;

const MAX_CHARACTERS: usize = 100;

/// The name a Publisher goes by, shown beside their Newsletters. Required.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayName(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("display name {0}")]
pub struct DisplayNameError(#[from] pub SingleLineTextError);

impl DisplayName {
    /// Surrounding whitespace is dropped; what remains must be 1 to 100 characters, contain no `<`
    /// or `>` and no control character.
    pub fn new(raw: &str) -> Result<Self, DisplayNameError> {
        Ok(Self(parse_single_line(raw, MAX_CHARACTERS)?))
    }
}

impl AsRef<str> for DisplayName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Display for DisplayName {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayName, DisplayNameError};
    use crate::domain::access::values::single_line_text::SingleLineTextError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn the_limit_is_allowed() {
        assert_ok!(DisplayName::new(&"a".repeat(100)));
    }

    #[test]
    fn one_over_the_limit_is_refused() {
        assert_err_eq!(
            DisplayName::new(&"a".repeat(100 + 1)),
            DisplayNameError(SingleLineTextError::TooLong { max: 100 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            DisplayName::new("  "),
            DisplayNameError(SingleLineTextError::Empty)
        );
    }

    #[test]
    fn a_line_break_is_refused() {
        assert_err_eq!(
            DisplayName::new("Ada\nLovelace"),
            DisplayNameError(SingleLineTextError::ControlCharacter)
        );
    }

    #[test]
    fn brackets_slashes_and_quotes_are_allowed() {
        for name in [
            "Smith (UK) Ltd",
            "A/B Ltd",
            "Ada \"Countess\" [King]",
            "AT&T {EU}",
        ] {
            assert_ok!(DisplayName::new(name));
        }
    }

    #[test]
    fn angle_brackets_are_refused() {
        assert_err_eq!(
            DisplayName::new("<b>Ada</b>"),
            DisplayNameError(SingleLineTextError::ForbiddenCharacter('<'))
        );
    }

    #[test]
    fn surrounding_whitespace_is_dropped() {
        assert_eq!(
            DisplayName::new("  Ada Lovelace ").unwrap().as_ref(),
            "Ada Lovelace"
        );
    }
}
