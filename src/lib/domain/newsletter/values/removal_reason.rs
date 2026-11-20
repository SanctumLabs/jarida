use crate::domain::newsletter::values::safe_string::{SafeString, SafeStringError};
use thiserror::Error;

const MAX_CHARACTERS: usize = 500;

/// Why an Admin made a Removal. It goes into the Audit Event only and is never shown to the
/// Subscriber.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemovalReason(SafeString);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("removal reason {0}")]
pub struct RemovalReasonError(#[from] SafeStringError);

impl RemovalReason {
    /// Surrounding whitespace is dropped; what remains must be 1 to 500 characters.
    pub fn new(raw: &str) -> Result<Self, RemovalReasonError> {
        Ok(Self(SafeString::parse_up_to(
            raw.trim().to_string(),
            MAX_CHARACTERS,
        )?))
    }
}

impl AsRef<str> for RemovalReason {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{RemovalReason, RemovalReasonError};
    use crate::domain::newsletter::values::safe_string::SafeStringError;
    use claims::{assert_err_eq, assert_ok};

    #[test]
    fn five_hundred_characters_is_allowed() {
        assert_ok!(RemovalReason::new(&"a".repeat(500)));
    }

    #[test]
    fn five_hundred_and_one_is_refused() {
        assert_err_eq!(
            RemovalReason::new(&"a".repeat(501)),
            RemovalReasonError(SafeStringError::TooLong { max: 500 })
        );
    }

    #[test]
    fn blank_is_refused() {
        assert_err_eq!(
            RemovalReason::new("  \n "),
            RemovalReasonError(SafeStringError::Empty)
        );
    }

    #[test]
    fn reasons_are_trimmed() {
        assert_eq!(
            RemovalReason::new("  asked by phone ").unwrap().as_ref(),
            "asked by phone"
        );
    }
}
