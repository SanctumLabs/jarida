use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use thiserror::Error;

const MAX_CHARACTERS: usize = 2000;

/// What a Newsletter is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Description(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("description {0}")]
pub struct DescriptionError(#[from] SafeStringError);

impl Description {
    /// Surrounding whitespace is dropped; what remains must be 1 to 2 000 characters.
    pub fn new(raw: &str) -> Result<Self, DescriptionError> {
        Ok(Self(SafeString::parse_up_to(
            raw.trim().to_string(),
            MAX_CHARACTERS,
        )?))
    }
}

impl AsRef<str> for Description {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{Description, DescriptionError};
    use crate::domain::newsletter::values::safe_string::SafeStringError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn two_thousand_characters_is_allowed() {
        assert_ok!(Description::new(&"a".repeat(2000)));
    }

    #[test]
    fn two_thousand_and_one_is_refused() {
        assert_err_eq!(
            Description::new(&"a".repeat(2001)),
            DescriptionError(SafeStringError::TooLong { max: 2000 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            Description::new(" \n "),
            DescriptionError(SafeStringError::Empty)
        );
    }

    #[test]
    fn descriptions_are_trimmed() {
        assert_eq!(
            Description::new("  Rust news. ").unwrap().as_ref(),
            "Rust news."
        );
    }
}
