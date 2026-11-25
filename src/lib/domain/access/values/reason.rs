use thiserror::Error;

const MAX_CHARACTERS: usize = 1000;

/// Why an Admin rejected or suspended a Publisher, as the Publisher is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReasonError {
    #[error("reason must not be empty")]
    Empty,

    #[error("reason must be at most {MAX_CHARACTERS} characters")]
    TooLong,
}

impl Reason {
    /// Surrounding whitespace is dropped; what remains must be 1 to 1000 characters.
    pub fn new(raw: &str) -> Result<Self, ReasonError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ReasonError::Empty);
        }
        if trimmed.chars().count() > MAX_CHARACTERS {
            return Err(ReasonError::TooLong);
        }
        Ok(Self(trimmed.to_string()))
    }
}

impl AsRef<str> for Reason {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Reason, ReasonError};
    use claims::assert_err_eq;

    #[test]
    fn surrounding_whitespace_is_dropped() {
        assert_eq!(Reason::new("  no website ").unwrap().as_ref(), "no website");
    }

    #[test]
    fn a_blank_reason_is_refused() {
        assert_err_eq!(Reason::new("  \n"), ReasonError::Empty);
    }

    #[test]
    fn a_reason_is_at_most_1000_characters() {
        assert!(Reason::new(&"a".repeat(1000)).is_ok());
        assert_err_eq!(Reason::new(&"a".repeat(1001)), ReasonError::TooLong);
    }
}
